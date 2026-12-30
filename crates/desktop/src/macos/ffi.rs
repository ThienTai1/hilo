//! Minimal macOS C bindings used by the read-only desktop backend.
//!
//! Accessibility APIs are not exposed by the object wrappers in the cargo
//! registry yet, so this module declares only the handful of ApplicationServices
//! functions and constants needed for permission checks, attribute reads, and
//! AXValue geometry decoding.

#![allow(non_snake_case, non_upper_case_globals)]

use std::ffi::c_void;

use core_foundation::array::CFArrayRef;
use core_foundation::base::{Boolean, CFTypeRef};
use core_foundation::dictionary::CFDictionaryRef;
use core_foundation::string::CFStringRef;

pub type Pid = i32;
pub type AXError = i32;
pub type AXUIElementRef = CFTypeRef;
pub type AXValueType = u32;

/// `kAXValueTypeCGPoint` / `kAXValueCGPointType`.
pub const K_AX_VALUE_CG_POINT_TYPE: AXValueType = 1;
/// `kAXValueTypeCGSize` / `kAXValueCGSizeType`.
pub const K_AX_VALUE_CG_SIZE_TYPE: AXValueType = 2;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    pub fn AXIsProcessTrusted() -> Boolean;
    pub fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> Boolean;
    pub static kAXTrustedCheckOptionPrompt: CFStringRef;
    pub fn AXUIElementCreateApplication(pid: Pid) -> AXUIElementRef;
    pub fn AXUIElementSetMessagingTimeout(
        element: AXUIElementRef,
        timeout_in_seconds: f32,
    ) -> AXError;
    pub fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AXError;
    pub fn AXUIElementCopyActionNames(element: AXUIElementRef, names: *mut CFArrayRef) -> AXError;
    pub fn AXValueGetValue(
        value: CFTypeRef,
        the_type: AXValueType,
        value_ptr: *mut c_void,
    ) -> Boolean;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    pub fn CGPreflightScreenCaptureAccess() -> bool;
    pub fn CGRequestScreenCaptureAccess() -> bool;
}
