//! On-screen window discovery through CoreGraphics.
//!
//! `CGWindowListCopyWindowInfo` returns front-to-back window dictionaries. We
//! keep only normal application windows (layer 0, non-zero size, visible alpha)
//! and exclude Hilo's own process.

use std::ffi::c_void;

use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_graphics::window::{
    copy_window_info, kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowIsOnscreen,
    kCGWindowLayer, kCGWindowListExcludeDesktopElements, kCGWindowListOptionOnScreenOnly,
    kCGWindowName, kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID,
};

use crate::error::{DesktopError, Result};
use crate::types::{Rect, WindowInfo};

pub fn list_windows() -> Result<Vec<WindowInfo>> {
    let options = kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements;
    let Some(array) = copy_window_info(options, kCGNullWindowID) else {
        return Err(DesktopError::Accessibility(
            "CGWindowListCopyWindowInfo returned no window list".into(),
        ));
    };
    let current_pid = std::process::id();
    let mut windows = Vec::new();

    for item in array.iter() {
        let dict_ptr = *item as CFDictionaryRef;
        if dict_ptr.is_null() {
            continue;
        }
        // SAFETY: CGWindowListCopyWindowInfo returns an array of CFDictionary
        // objects owned by the array; wrapping under the get rule retains each
        // dictionary for the duration of this iteration. The CoreGraphics
        // window keys are immutable framework CFString constants.
        let (dict, key_number, key_layer, key_pid, key_onscreen, key_alpha, key_owner, key_name) = unsafe {
            (
                TCFType::wrap_under_get_rule(dict_ptr),
                kCGWindowNumber as *const c_void,
                kCGWindowLayer as *const c_void,
                kCGWindowOwnerPID as *const c_void,
                kCGWindowIsOnscreen as *const c_void,
                kCGWindowAlpha as *const c_void,
                kCGWindowOwnerName as *const c_void,
                kCGWindowName as *const c_void,
            )
        };

        let Some(id) = number_i64(&dict, key_number) else {
            continue;
        };
        if id <= 0 {
            continue;
        }
        if number_i64(&dict, key_layer).unwrap_or(0) != 0 {
            continue;
        }
        let pid = number_i64(&dict, key_pid).unwrap_or(0);
        if pid <= 0 || pid as u32 == current_pid {
            continue;
        }
        let Some(bounds) = bounds(&dict) else {
            continue;
        };
        if bounds.width <= 0.0 || bounds.height <= 0.0 {
            continue;
        }
        let on_screen = bool_value(&dict, key_onscreen).unwrap_or(true);
        if !on_screen {
            continue;
        }
        let alpha = number_i64_f64(&dict, key_alpha).unwrap_or(1.0);
        if alpha <= 0.0 {
            continue;
        }

        windows.push(WindowInfo {
            id: id as u64,
            pid: pid as u32,
            app: string_value(&dict, key_owner),
            title: string_value(&dict, key_name),
            layer: 0,
            on_screen,
            bounds,
        });
    }

    Ok(windows)
}

/// Read a dictionary value as a retained `CFType`. The key is passed as a raw
/// `CFStringRef` pointer so untyped CoreFoundation dictionaries work directly.
fn value(dict: &CFDictionary, key: *const c_void) -> Option<CFType> {
    let raw: *const c_void = *dict.find(key)?;
    if raw.is_null() {
        return None;
    }
    // SAFETY: the dictionary owns the value; wrap_under_get_rule retains it
    // before the returned CFType releases it on drop.
    Some(unsafe { TCFType::wrap_under_get_rule(raw as CFTypeRef) })
}

fn string_value(dict: &CFDictionary, key: *const c_void) -> String {
    value(dict, key)
        .and_then(|value| value.downcast::<CFString>())
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn number_i64(dict: &CFDictionary, key: *const c_void) -> Option<i64> {
    value(dict, key)
        .and_then(|value| value.downcast::<CFNumber>())
        .and_then(|value| value.to_i64())
}

fn number_i64_f64(dict: &CFDictionary, key: *const c_void) -> Option<f64> {
    value(dict, key)
        .and_then(|value| value.downcast::<CFNumber>())
        .and_then(|value| value.to_f64())
}

fn bool_value(dict: &CFDictionary, key: *const c_void) -> Option<bool> {
    value(dict, key)
        .and_then(|value| value.downcast::<CFBoolean>())
        .map(bool::from)
}

fn bounds(dict: &CFDictionary) -> Option<Rect> {
    // SAFETY: kCGWindowBounds is an immutable framework CFString constant.
    let key_bounds = unsafe { kCGWindowBounds as *const c_void };
    let bounds = value(dict, key_bounds)?.downcast::<CFDictionary>()?;
    let number = |name: &str| -> Option<f64> {
        let key = CFString::new(name);
        value(&bounds, key.as_CFTypeRef())?
            .downcast::<CFNumber>()?
            .to_f64()
    };
    Some(Rect {
        x: number("X")?,
        y: number("Y")?,
        width: number("Width")?,
        height: number("Height")?,
    })
}
