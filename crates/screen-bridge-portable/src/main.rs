#![windows_subsystem = "windows"]

mod bundle;
mod check;
mod clipboard;
mod runtime;
mod session;
mod window;

use std::process::ExitCode;

#[cfg(bundled)]
const PAYLOAD: &[u8] = include_bytes!(env!("SCREENBRIDGE_PORTABLE_PAYLOAD"));
#[cfg(not(bundled))]
const PAYLOAD: &[u8] = &[];

fn main() -> ExitCode {
    let check = std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--check");
    let result = if check {
        runtime::prepare().and_then(|runtime| runtime.check())
    } else {
        window::run()
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if !check {
                native_windows_gui::error_message("ScreenBridge", &format!("{error:#}"));
            }
            ExitCode::FAILURE
        }
    }
}
