//! Non-prompting permission checks.

use crate::types::Permissions;

use super::ffi::{AXIsProcessTrusted, CGPreflightScreenCaptureAccess};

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
