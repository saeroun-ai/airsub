//! The system's log: extensions have no terminal. See docs/camera-macos.md for how to read it.

use objc2_foundation::{NSString, ns_string};

unsafe extern "C-unwind" {
    fn NSLog(format: *const NSString, ...);
}

pub fn error(message: &str) {
    let message = NSString::from_str(message);
    let message: *const NSString = &*message;
    // SAFETY: the format needs exactly one object, which lives until the end of the call.
    unsafe { NSLog(ns_string!("AirSub Camera: %{public}@"), message) };
}
