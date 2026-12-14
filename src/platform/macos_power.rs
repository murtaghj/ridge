//! macOS: holding the machine awake while agents work, and the Dock badge.

use std::ffi::c_void;

use objc2_app_kit::NSApplication;
use objc2_foundation::{MainThreadMarker, NSString, ns_string};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(kind: *const c_void, level: u32, reason: *const c_void, id: *mut u32) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

/// `kIOPMAssertionLevelOn`.
const LEVEL_ON: u32 = 255;

fn cf(s: &NSString) -> *const c_void {
    // NSString is toll-free bridged to CFString.
    (s as *const NSString).cast()
}

/// Stops the Mac idle-sleeping while held (the display may still sleep).
#[derive(Default)]
pub struct PowerAssertion {
    id: Option<u32>,
}

impl PowerAssertion {
    /// Hold or release. Asking for what is already so does nothing.
    pub fn set(&mut self, on: bool) {
        match (on, self.id) {
            (true, None) => {
                let mut id = 0u32;
                // SAFETY: constant strings and a valid out-pointer.
                let status = unsafe {
                    IOPMAssertionCreateWithName(
                        cf(ns_string!("PreventUserIdleSystemSleep")),
                        LEVEL_ON,
                        cf(ns_string!("Ridge: an agent is working")),
                        &mut id,
                    )
                };
                if status == 0 {
                    self.id = Some(id);
                } else {
                    log::warn!("could not keep the Mac awake (IOKit status {status})");
                }
            },
            (false, Some(id)) => {
                // SAFETY: an id IOKit gave us, released once.
                unsafe { IOPMAssertionRelease(id) };
                self.id = None;
            },
            _ => {},
        }
    }

    pub fn held(&self) -> bool {
        self.id.is_some()
    }
}

impl Drop for PowerAssertion {
    fn drop(&mut self) {
        self.set(false);
    }
}

/// Show `count` on the Dock icon; nothing at zero.
pub fn set_dock_badge(count: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let label = (count > 0).then(|| NSString::from_str(&crate::chrome::strip::count_label(count)));
    // SAFETY: AppKit on the main thread.
    unsafe { NSApplication::sharedApplication(mtm).dockTile().setBadgeLabel(label.as_deref()) };
}
