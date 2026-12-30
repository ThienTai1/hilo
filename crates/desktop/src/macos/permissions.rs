//! Permission checks and explicit macOS permission prompts.

use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;

use crate::types::{PermissionRequest, Permissions};

use super::ffi::{
    AXIsProcessTrusted, AXIsProcessTrustedWithOptions, CGPreflightScreenCaptureAccess,
    CGRequestScreenCaptureAccess, kAXTrustedCheckOptionPrompt,
};

pub fn check() -> Permissions {
    // SAFETY: both functions take no arguments and are safe to call from any
    // thread. They only read the current process's TCC authorization state.
    let accessibility = unsafe { AXIsProcessTrusted() != 0 };
    let screen_recording = unsafe { CGPreflightScreenCaptureAccess() };
    Permissions {
        accessibility,
        screen_recording,
    }
}

pub fn request() -> PermissionRequest {
    let before = check();
    let accessibility_prompted = if before.accessibility {
        false
    } else {
        prompt_accessibility();
        true
    };
    let screen_recording_prompted = if before.screen_recording {
        false
    } else {
        // SAFETY: CGRequestScreenCaptureAccess takes no arguments. It prompts
        // if authorization has not been determined, and does not re-prompt a
        // previously denied process. Its return value is the current status,
        // which can still be false while the user responds.
        let _ = unsafe { CGRequestScreenCaptureAccess() };
        true
    };
    PermissionRequest {
        permissions: check(),
        accessibility_prompted,
        screen_recording_prompted,
    }
}

fn prompt_accessibility() {
    // SAFETY: kAXTrustedCheckOptionPrompt is an immutable framework CFString
    // constant. wrap_under_get_rule retains it for the CFString wrapper.
    let key = unsafe { CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt) };
    let options = CFDictionary::from_CFType_pairs(&[(key, CFBoolean::true_value())]);
    // SAFETY: options is a valid CFDictionary containing the documented prompt
    // key. Prompting occurs asynchronously and does not change the return value.
    let _ = unsafe { AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) };
}
