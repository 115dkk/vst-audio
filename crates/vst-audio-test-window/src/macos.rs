//! macOS window-server queries for observing another process's windows.
//!
//! These read the window server's own list through CoreGraphics, so they see
//! what is drawn on screen rather than the owning process's AppKit state.
//! Owner PID, layer and the on-screen filter need no Screen Recording
//! permission; window names do, so they are never read.
use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowLayer,
    kCGWindowOwnerPID,
};

/// Number of windows the window server lists on screen at the normal window
/// layer (0) for the process `pid`. This is the window server's view, not
/// the owning process's AppKit state.
pub fn on_screen_windows(pid: u32) -> usize {
    // `None` means there is no window-server session to ask, which counts as
    // no windows. Otherwise the returned `CFRetained` owns the copied list.
    let Some(list) =
        CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, kCGNullWindowID)
    else {
        return 0;
    };
    // SAFETY: `kCGWindowLayer` is an immutable `const CFStringRef` that
    // CoreGraphics (available since macOS 10.5) exports and the dynamic loader
    // binds before any Rust code runs; nothing ever writes it, and the binding
    // declares its real type, so this is a plain load of a non-null string
    // reference that lives for the whole process.
    let layer_key: &CFString = unsafe { kCGWindowLayer };
    // SAFETY: as above, `kCGWindowOwnerPID` is an immutable CoreGraphics
    // `const CFStringRef` bound at load time and never written.
    let pid_key: &CFString = unsafe { kCGWindowOwnerPID };
    // SAFETY: `CGWindowListCopyWindowInfo` documents its result as an array of
    // `CFDictionaryRef`, so every element is a CoreFoundation object and the
    // array may be viewed as holding `CFType`. Each element is still
    // type-checked with `downcast` below. `list` owns the array (Copy rule) and
    // outlives this borrow, and no mutable handle to it exists.
    let windows = unsafe { list.cast_unchecked::<CFType>() };
    windows
        .iter()
        .filter_map(|window| window.downcast::<CFDictionary>().ok())
        .filter(|window| {
            number(window, layer_key) == Some(0) && number(window, pid_key) == Some(i64::from(pid))
        })
        .count()
}

/// The integer stored under `key` in one window-information dictionary, or
/// `None` when the key is missing or its value is not a CFNumber that fits
/// in `i64`.
fn number(window: &CFDictionary, key: &CFString) -> Option<i64> {
    // SAFETY: window-information dictionaries are keyed by the `kCGWindow*`
    // `CFStringRef` constants, and their values are all CoreFoundation objects
    // (CFNumber, CFString, CFBoolean, and a CFDictionary for the bounds), so
    // `CFDictionary<CFString, CFType>` describes them. `get` only passes `key`
    // to `CFDictionaryGetValue` and retains the value it returns; the caller's
    // `CFRetained` keeps the dictionary alive for this borrow.
    let window = unsafe { window.cast_unchecked::<CFString, CFType>() };
    window.get(key)?.downcast::<CFNumber>().ok()?.as_i64()
}
