/// Platform-specific setup hook for macOS.
///
/// Hides the app from the Dock (tray-only app) by setting the activation policy
/// to accessory. The system tray uses Tauri's built-in tray (NSStatusBar) and
/// does not depend on AppIndicator/libayatana.
///
/// Also disables the main window's drop shadow, since a transparent undecorated
/// window otherwise gets a default AppKit shadow that shows up as a faint halo
/// around the CSS-rounded overlay content.
// The `objc` crate's `msg_send!`/`class!` macros expand a `cfg(feature = "cargo-clippy")`
// check that clippy's stable check-cfg lint doesn't recognize; this is upstream, not ours.
#[allow(unexpected_cfgs)]
pub fn setup(app: &tauri::App) {
    use tauri::Manager;

    // NSApplicationActivationPolicyAccessory = 1 (no Dock icon).
    unsafe {
        use objc::runtime::Object;
        use objc::{class, msg_send, sel, sel_impl};
        let ns_app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![ns_app, setActivationPolicy: 1_isize];
    }
    tracing::info!("macOS: set activation policy to accessory (no dock icon)");

    if let Some(window) = app.get_webview_window("main") {
        if let Err(e) = window.set_shadow(false) {
            tracing::warn!("macOS: failed to disable window shadow: {e}");
        }
    }
}
/// Show a native NSAlert asking the user to confirm quitting.
///
/// Returns true when the user chooses Quit. Must be called on the main thread,
/// since `runModal` drives a nested AppKit run loop.
// The `objc` crate's `msg_send!`/`class!` macros expand a `cfg(feature = "cargo-clippy")`
// check that clippy's stable check-cfg lint doesn't recognize; this is upstream, not ours.
#[allow(unexpected_cfgs)]
pub fn confirm_quit_dialog() -> bool {
    use objc::runtime::{Object, YES};
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::CString;

    // Returned by runModal for the first button added to the alert.
    const NS_ALERT_FIRST_BUTTON_RETURN: i64 = 1000;
    // NSAlertStyleInformational.
    const NS_ALERT_STYLE_INFORMATIONAL: usize = 1;

    let strings = (
        CString::new("Quit Synapt?"),
        CString::new(
            "Your paired devices and file index are kept. Synapt will stop responding to its global shortcut until you launch it again.",
        ),
        CString::new("Quit"),
        CString::new("Cancel"),
    );
    let (message, informative, quit, cancel) = match strings {
        (Ok(m), Ok(i), Ok(q), Ok(c)) => (m, i, q, c),
        _ => {
            tracing::warn!("macOS: could not build quit dialog text, quitting without confirmation");
            return true;
        }
    };

    unsafe {
        // Synapt runs as an accessory app with no Dock icon, so it is not the
        // active application. Without activating first the alert opens behind
        // whatever the user is currently looking at.
        let ns_app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![ns_app, activateIgnoringOtherApps: YES];

        let alert: *mut Object = msg_send![class!(NSAlert), alloc];
        let alert: *mut Object = msg_send![alert, init];
        let _: () = msg_send![alert, setAlertStyle: NS_ALERT_STYLE_INFORMATIONAL];
        let _: () = msg_send![alert, setMessageText: ns_string(&message)];
        let _: () = msg_send![alert, setInformativeText: ns_string(&informative)];
        // The first button added is the default, triggered by Return.
        let _: () = msg_send![alert, addButtonWithTitle: ns_string(&quit)];
        let _: () = msg_send![alert, addButtonWithTitle: ns_string(&cancel)];

        let response: i64 = msg_send![alert, runModal];
        let _: () = msg_send![alert, release];

        response == NS_ALERT_FIRST_BUTTON_RETURN
    }
}

/// Resident size and physical memory footprint of this process, in bytes.
///
/// `phys_footprint` is the figure Activity Monitor and `vmmap` report, and is
/// the one that reflects real RAM pressure: RSS alone misses some dirty
/// mappings, and VSZ on Apple silicon is dominated by hundreds of gigabytes of
/// reserved address space that was never backed by memory. Returns None when
/// the kernel call fails.
pub fn memory_usage_bytes() -> Option<(u64, u64)> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // `rusage_info_t` is `void *`, so the parameter type is `void **`, but the
    // kernel writes the struct itself there: the documented call casts the
    // address of a `rusage_info_v2` to that type rather than passing a pointer
    // to a pointer.
    // SAFETY: the buffer is a zeroed rusage_info_v2, which is what the kernel
    // fills in for the RUSAGE_INFO_V2 flavour.
    let rc = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as i32,
            libc::RUSAGE_INFO_V2,
            info.as_mut_ptr() as *mut libc::rusage_info_t,
        )
    };
    if rc != 0 {
        tracing::warn!("macOS: proc_pid_rusage failed with code {rc}");
        return None;
    }
    // SAFETY: proc_pid_rusage returned success, so the struct is initialised.
    let info = unsafe { info.assume_init() };
    Some((info.ri_resident_size, info.ri_phys_footprint))
}

/// Wrap a NUL-terminated C string in an autoreleased NSString.
///
/// # Safety
/// Must be called on the main thread, where AppKit keeps an autorelease pool
/// around for the duration of the current event loop iteration.
#[allow(unexpected_cfgs)]
unsafe fn ns_string(text: &std::ffi::CStr) -> *mut objc::runtime::Object {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    let s: *mut Object = msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()];
    s
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGDisplayPixelsHigh(display: u32) -> usize;
}

/// AppKit's NSPoint, passed by value to `setFrameTopLeftPoint:`.
#[repr(C)]
struct NsPoint {
    x: f64,
    y: f64,
}

/// Move a window's top-left corner to a global position in points, applying it
/// before this call returns.
///
/// Tauri's `set_position` queues the move on the main dispatch queue, so when it
/// runs on the main thread right before `show()` the window appears at its old
/// position and jumps a moment later. Doing the move synchronously avoids that.
/// Must run on the main thread; returns an error otherwise so the caller can
/// fall back to `set_position`.
// The `objc` crate's `msg_send!` macro expands a `cfg(feature = "cargo-clippy")`
// check that clippy's stable check-cfg lint doesn't recognize; this is upstream, not ours.
#[allow(unexpected_cfgs)]
pub fn set_window_top_left_sync(window: &tauri::WebviewWindow, x: f64, y: f64) -> Result<(), String> {
    use objc::runtime::Object;
    use objc::{msg_send, sel, sel_impl};

    if unsafe { libc::pthread_main_np() } == 0 {
        return Err("not on the main thread".to_string());
    }
    let ns_window = window.ns_window().map_err(|e| e.to_string())? as *mut Object;
    if ns_window.is_null() {
        return Err("no native window".to_string());
    }
    // AppKit's origin is the bottom-left of the main display, y growing upwards;
    // flip the top-left based position the same way tao does.
    let main_height = unsafe { CGDisplayPixelsHigh(CGMainDisplayID()) } as f64;
    let point = NsPoint { x, y: main_height - y };
    unsafe {
        let _: () = msg_send![ns_window, setFrameTopLeftPoint: point];
    }
    Ok(())
}
