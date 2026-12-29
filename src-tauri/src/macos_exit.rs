//! macOS native exit interception.
//!
//! Tauri/tao only surfaces `RunEvent::ExitRequested` for window-close and
//! `app.exit()` paths. The standard AppKit termination path (Cmd+Q, Dock
//! "Quit", AppleScript `quit`, logout/shutdown) goes straight through
//! `NSApplication` -> `applicationShouldTerminate:` on its delegate and would
//! otherwise bypass our "stop / keep server" decision, killing the app while
//! leaving the MinIO child process orphaned.
//!
//! This module installs an `applicationShouldTerminate:` implementation on the
//! delegate's dynamic class at startup:
//! - no managed server running          -> allow terminate now
//! - exit behavior = stop               -> stop server, allow terminate now
//! - exit behavior = keep               -> leave server alive, allow terminate
//! - exit behavior = ask                -> cancel terminate and ask the UI
//!   (the UI then calls the `finish_exit` command, which goes through
//!   `app.exit()` and our `ExitRequested` handler with the decision applied)

#[cfg(target_os = "macos")]
mod imp {
    use crate::commands::SharedService;
    use crate::settings::ExitBehavior;
    use objc2::ffi::{class_addMethod, object_getClass};
    use objc2::runtime::{AnyClass, AnyObject, Sel};
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use std::ffi::CString;
    use std::sync::OnceLock;
    use tauri::{AppHandle, Manager};

    static APP_FOR_EXIT: OnceLock<AppHandle> = OnceLock::new();

    // NSTerminateNow / NSTerminateCancel
    const NS_TERMINATE_NOW: usize = 1;
    const NS_TERMINATE_CANCEL: usize = 0;

    pub fn install(app: AppHandle) {
        let _ = APP_FOR_EXIT.set(app.clone());

        let Some(mtm) = MainThreadMarker::new() else {
            log::warn!("macos_exit: not on main thread, skipping hook");
            return;
        };
        let nsapp = NSApplication::sharedApplication(mtm);
        let Some(delegate) = nsapp.delegate() else {
            log::warn!("macos_exit: no NSApplication delegate, skipping hook");
            return;
        };

        // SAFETY: we only read the object pointer to look up its dynamic class.
        let obj_ptr: *const AnyObject = &*delegate as *const _ as *const AnyObject;
        let cls: *const AnyClass = unsafe { object_getClass(obj_ptr) };
        if cls.is_null() {
            log::warn!("macos_exit: delegate class is null");
            return;
        }

        let sel = Sel::register(c"applicationShouldTerminate:");
        let types = CString::new("Q@:@").expect("valid type encoding");

        type ShouldTerminateFn = unsafe extern "C-unwind" fn(
            *mut AnyObject,
            Sel,
            *mut AnyObject,
        ) -> usize;
        let f: ShouldTerminateFn = application_should_terminate;
        // SAFETY: `f` has the C ABI signature matching the method encoding `Q@:@`.
        let imp: objc2::runtime::Imp = unsafe { std::mem::transmute(f as *const ()) };

        // SAFETY: `cls` points to the live delegate class; `sel` is valid;
        // `imp` matches the signature `Q@:@`; `types` lives for the call.
        let added = unsafe {
            class_addMethod(cls as *mut AnyClass, sel, imp, types.as_ptr())
        };
        if added.into() {
            log::info!("macos_exit: installed applicationShouldTerminate: hook");
        } else {
            // Method already exists (e.g. the delegate class defines it); we do
            // not override third-party implementations.
            log::warn!(
                "macos_exit: applicationShouldTerminate: already exists on delegate class; \
                 native quit will rely on the default behaviour"
            );
        }
    }

    unsafe extern "C-unwind" fn application_should_terminate(
        _this: *mut AnyObject,
        _cmd: Sel,
        _sender: *mut AnyObject,
    ) -> usize {
        decide_terminate()
    }

    fn decide_terminate() -> usize {
        if crate::exit_allowed() {
            return NS_TERMINATE_NOW;
        }
        let Some(app) = APP_FOR_EXIT.get() else {
            return NS_TERMINATE_NOW;
        };
        let Some(service) = app.try_state::<SharedService>() else {
            return NS_TERMINATE_NOW;
        };
        if !service.has_any_running_server() {
            return NS_TERMINATE_NOW;
        }
        match service.settings().exit_behavior {
            ExitBehavior::Stop => {
                service.proc.shutdown(true);
                NS_TERMINATE_NOW
            }
            ExitBehavior::Keep => {
                service.proc.shutdown(false);
                NS_TERMINATE_NOW
            }
            ExitBehavior::Ask => {
                // When the window is hidden in tray mode, bring it back so
                // the confirm dialog is visible.
                crate::tray::show_main_window(app);
                let _ = service.emit_exit_confirm();
                NS_TERMINATE_CANCEL
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn install(_app: tauri::AppHandle) {}
}

pub use imp::install;
