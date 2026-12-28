//! Read-only macOS Accessibility (`AXUIElement`) snapshots.
//!
//! Every call here is synchronous and runs inside `spawn_blocking`. Raw
//! Accessibility references are wrapped in [`AxElement`], which releases them
//! with `CFRelease` on drop. No raw pointer crosses an `.await`.

use std::ffi::c_void;
use std::ptr;

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFRelease, CFRetain, CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_graphics::geometry::{CGPoint, CGSize};

use crate::error::{DesktopError, Result};
use crate::types::{Element, Observation, ObserveOptions, Rect, WindowInfo};

use super::ffi::{
    AXIsProcessTrusted, AXUIElementCopyActionNames, AXUIElementCopyAttributeValue,
    AXUIElementCreateApplication, AXUIElementSetMessagingTimeout, AXValueGetValue,
    K_AX_VALUE_CG_POINT_TYPE, K_AX_VALUE_CG_SIZE_TYPE,
};
use super::windows;

const MESSAGING_TIMEOUT_SECS: f32 = 2.0;
const MAX_TREE_DEPTH: usize = 40;
const MAX_VISITED_NODES: usize = 5_000;
const MAX_WINDOW_SCORE: f64 = 1_500.0;

struct AxElement(CFTypeRef);

impl AxElement {
    fn from_create(ptr: CFTypeRef) -> Option<Self> {
        (!ptr.is_null()).then_some(Self(ptr))
    }

    /// Retain a borrowed Accessibility reference from a CFArray or attribute.
    fn retain(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            // SAFETY: ptr is a non-null CFType/AXUIElement reference supplied by
            // the Accessibility API or a CFArray owned by it.
            Some(Self(unsafe { CFRetain(ptr) }))
        }
    }

    fn raw(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for AxElement {
    fn drop(&mut self) {
        // SAFETY: every AxElement owns one retain/create reference.
        unsafe { CFRelease(self.0) };
    }
}

/// Snapshot one window. `target` must come from the same live window list.
pub fn observe_window(target: &WindowInfo, options: ObserveOptions) -> Result<Observation> {
    // SAFETY: AXIsProcessTrusted has no arguments and only reads TCC state.
    if unsafe { AXIsProcessTrusted() } == 0 {
        return Err(DesktopError::AccessibilityPermission);
    }

    // SAFETY: AXUIElementCreateApplication returns a retained application
    // element for the given PID, or null if allocation fails.
    let app = AxElement::from_create(unsafe { AXUIElementCreateApplication(target.pid as i32) })
        .ok_or_else(|| {
            DesktopError::WindowNotAccessible(
                target.id,
                "could not create an accessibility application element".into(),
            )
        })?;
    // SAFETY: app is a valid AXUIElement. A timeout prevents a hung app from
    // blocking the blocking-pool worker forever.
    unsafe {
        AXUIElementSetMessagingTimeout(app.raw(), MESSAGING_TIMEOUT_SECS);
    }

    let root = select_window(&app, target).ok_or_else(|| {
        DesktopError::WindowNotAccessible(
            target.id,
            "no accessibility window matched the window ID".into(),
        )
    })?;

    Ok(traverse(target, &root, options.clamped()))
}

fn select_window(app: &AxElement, target: &WindowInfo) -> Option<AxElement> {
    let value = copy_attr(app, "AXWindows")?;
    let array = value.downcast::<CFArray>()?;
    let count = array.len();
    let mut best: Option<(f64, AxElement)> = None;

    for item in array.iter() {
        let Some(element) = AxElement::retain(*item as CFTypeRef) else {
            continue;
        };
        let title = attr_text(&element, "AXTitle").unwrap_or_default();
        let position = attr_point(&element, "AXPosition");
        let size = attr_size(&element, "AXSize");

        let mut score = if title == target.title { 0.0 } else { 2_000.0 };
        if let (Some(position), Some(size)) = (position, size) {
            let dx = position.x - target.bounds.x;
            let dy = position.y - target.bounds.y;
            score += (dx * dx + dy * dy).sqrt();
            score += 0.25
                * ((size.width - target.bounds.width).abs()
                    + (size.height - target.bounds.height).abs());
        } else {
            score += 1_000.0;
        }

        if best
            .as_ref()
            .is_none_or(|(best_score, _)| score < *best_score)
        {
            best = Some((score, element));
        }
    }

    best.and_then(|(score, element)| {
        if count <= 1 || score < MAX_WINDOW_SCORE {
            Some(element)
        } else {
            None
        }
    })
}

fn traverse(target: &WindowInfo, root: &AxElement, options: ObserveOptions) -> Observation {
    let mut stack: Vec<(AxElement, usize)> = Vec::new();
    let mut visited = 0usize;
    let mut text = String::new();
    let mut text_truncated = false;
    let mut elements = Vec::new();
    let mut elements_truncated = false;

    if let Some(root) = AxElement::retain(root.raw()) {
        stack.push((root, 0));
    }

    while let Some((element, depth)) = stack.pop() {
        visited += 1;
        if visited > MAX_VISITED_NODES {
            elements_truncated = true;
            break;
        }
        let role = attr_text(&element, "AXRole").unwrap_or_default();
        if role.is_empty() {
            continue;
        }
        let subrole = attr_text(&element, "AXSubrole").unwrap_or_default();
        let secure = role == "AXSecureTextField" || subrole == "AXSecureTextField";
        let title = attr_text(&element, "AXTitle").unwrap_or_default();
        let description = attr_text(&element, "AXDescription").unwrap_or_default();
        let raw_value = if secure {
            None
        } else {
            attr_text(&element, "AXValue")
        };
        let placeholder = if secure {
            None
        } else {
            attr_text(&element, "AXPlaceholderValue")
        };
        let actions = if is_passive_role(&role) {
            Vec::new()
        } else {
            attr_actions(&element)
        };
        let interactive = !actions.is_empty() || is_interactive_role(&role);

        if is_text_role(&role) && !secure {
            let piece = raw_value
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .or_else(|| (!title.trim().is_empty()).then_some(title.as_str()))
                .or_else(|| (!description.trim().is_empty()).then_some(description.as_str()));
            if let Some(piece) = piece {
                append_text(&mut text, piece, options.max_chars, &mut text_truncated);
            }
        }

        if interactive {
            if elements.len() >= options.max_elements {
                elements_truncated = true;
            } else {
                let value = raw_value.filter(|value| !value.trim().is_empty());
                let label = [
                    title.as_str(),
                    description.as_str(),
                    placeholder.as_deref().unwrap_or(""),
                    value.as_deref().unwrap_or(""),
                ]
                .into_iter()
                .find(|candidate| !candidate.trim().is_empty())
                .unwrap_or("")
                .trim()
                .to_string();
                let value = value.filter(|value| value.trim() != label);
                let bounds = match (
                    attr_point(&element, "AXPosition"),
                    attr_size(&element, "AXSize"),
                ) {
                    (Some(position), Some(size)) => Some(Rect {
                        x: position.x,
                        y: position.y,
                        width: size.width,
                        height: size.height,
                    }),
                    _ => None,
                };
                elements.push(Element {
                    index: elements.len() + 1,
                    role: role.clone(),
                    label,
                    value,
                    focused: attr_bool(&element, "AXFocused").unwrap_or(false),
                    enabled: attr_bool(&element, "AXEnabled").unwrap_or(true),
                    bounds,
                    actions,
                    depth,
                });
            }
        }

        let limits_reached = text_truncated && elements.len() >= options.max_elements;
        if depth < MAX_TREE_DEPTH && !limits_reached {
            let children = attr_children(&element);
            for child in children.into_iter().rev() {
                stack.push((child, depth + 1));
            }
        }
    }

    Observation {
        window: target.clone(),
        text: text.trim_end().to_string(),
        text_truncated,
        elements,
        elements_truncated,
    }
}

fn append_text(text: &mut String, piece: &str, max_chars: usize, truncated: &mut bool) {
    let normalized = piece.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return;
    }
    let used = text.chars().count();
    let separator = usize::from(!text.is_empty());
    let needed = normalized.chars().count() + separator;
    if used + needed <= max_chars {
        if separator == 1 {
            text.push('\n');
        }
        text.push_str(&normalized);
        return;
    }
    let remaining = max_chars.saturating_sub(used + separator);
    if remaining > 0 {
        if separator == 1 {
            text.push('\n');
        }
        text.extend(normalized.chars().take(remaining));
    }
    *truncated = true;
}

fn copy_attr(element: &AxElement, attribute: &str) -> Option<CFType> {
    let name = CFString::new(attribute);
    let mut value: CFTypeRef = ptr::null();
    // SAFETY: element is a valid AXUIElement, name is a valid CFString, and
    // `value` is a valid out-pointer. On success the API returns a +1 reference.
    let error = unsafe {
        AXUIElementCopyAttributeValue(element.raw(), name.as_concrete_TypeRef(), &mut value)
    };
    if error != 0 || value.is_null() {
        None
    } else {
        // SAFETY: value was returned with the create rule.
        Some(unsafe { CFType::wrap_under_create_rule(value) })
    }
}

fn attr_text(element: &AxElement, attribute: &str) -> Option<String> {
    let value = copy_attr(element, attribute)?;
    if let Some(string) = value.downcast::<CFString>() {
        return Some(string.to_string());
    }
    if let Some(number) = value.downcast::<CFNumber>() {
        return number.to_f64().map(|number| number.to_string());
    }
    value
        .downcast::<CFBoolean>()
        .map(|flag| bool::from(flag).to_string())
}

fn attr_bool(element: &AxElement, attribute: &str) -> Option<bool> {
    copy_attr(element, attribute)?
        .downcast::<CFBoolean>()
        .map(bool::from)
}

fn attr_point(element: &AxElement, attribute: &str) -> Option<CGPoint> {
    let value = copy_attr(element, attribute)?;
    let mut point = CGPoint::default();
    // SAFETY: CGPoint is the layout expected by kAXValueCGPointType.
    let ok = unsafe {
        AXValueGetValue(
            value.as_CFTypeRef(),
            K_AX_VALUE_CG_POINT_TYPE,
            (&mut point as *mut CGPoint).cast::<c_void>(),
        )
    };
    (ok != 0).then_some(point)
}

fn attr_size(element: &AxElement, attribute: &str) -> Option<CGSize> {
    let value = copy_attr(element, attribute)?;
    let mut size = CGSize::default();
    // SAFETY: CGSize is the layout expected by kAXValueCGSizeType.
    let ok = unsafe {
        AXValueGetValue(
            value.as_CFTypeRef(),
            K_AX_VALUE_CG_SIZE_TYPE,
            (&mut size as *mut CGSize).cast::<c_void>(),
        )
    };
    (ok != 0).then_some(size)
}

fn attr_children(element: &AxElement) -> Vec<AxElement> {
    let Some(value) = copy_attr(element, "AXChildren") else {
        return Vec::new();
    };
    let Some(array) = value.downcast::<CFArray>() else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|item| AxElement::retain(*item as CFTypeRef))
        .collect()
}

fn attr_actions(element: &AxElement) -> Vec<String> {
    let mut names_ref: CFArrayRef = ptr::null();
    // SAFETY: element is a valid AXUIElement and names_ref is an out-pointer.
    let error = unsafe { AXUIElementCopyActionNames(element.raw(), &mut names_ref) };
    if error != 0 || names_ref.is_null() {
        return Vec::new();
    }
    // SAFETY: on success AXUIElementCopyActionNames returns a +1 CFArray.
    let array: CFArray = unsafe { TCFType::wrap_under_create_rule(names_ref) };
    array
        .iter()
        .filter_map(|item| {
            let raw = *item as CFStringRef;
            if raw.is_null() {
                return None;
            }
            // SAFETY: the array owns each CFString; wrap under get retains it.
            let name = unsafe { CFString::wrap_under_get_rule(raw) };
            let name = name.to_string();
            (!name.is_empty()).then_some(name)
        })
        .collect()
}

fn is_passive_role(role: &str) -> bool {
    matches!(role, "AXStaticText" | "AXHeading" | "AXImage")
}

fn is_text_role(role: &str) -> bool {
    matches!(role, "AXStaticText" | "AXHeading" | "AXLink")
}

fn is_interactive_role(role: &str) -> bool {
    matches!(
        role,
        "AXButton"
            | "AXCheckBox"
            | "AXRadioButton"
            | "AXPopUpButton"
            | "AXComboBox"
            | "AXMenuButton"
            | "AXMenuItem"
            | "AXMenuBarItem"
            | "AXLink"
            | "AXTextField"
            | "AXTextArea"
            | "AXSearchField"
            | "AXSlider"
            | "AXIncrementor"
            | "AXDisclosureTriangle"
            | "AXTab"
            | "AXTabGroup"
            | "AXColorWell"
            | "AXDateField"
            | "AXScrollBar"
    )
}

/// Resolve a window ID to its current metadata and observe it. Runs on the
/// blocking pool.
pub fn observe_window_id(window_id: u64, options: ObserveOptions) -> Result<Observation> {
    let windows = windows::list_windows()?;
    let target = windows
        .into_iter()
        .find(|window| window.id == window_id)
        .ok_or(DesktopError::WindowNotFound(window_id))?;
    observe_window(&target, options)
}
