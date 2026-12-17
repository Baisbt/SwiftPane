#![cfg_attr(not(test), windows_subsystem = "windows")]
mod audio;
mod bluetooth;
mod brightness;
#[cfg(test)]
mod checks;
mod devices;
mod icons;
mod integration;
mod media;
mod mixer;
mod panel;
mod render;
mod theme;
mod tray;
mod wifi;
mod window;

fn main() {
    if let Err(err) = window::run(
        std::env::args_os().any(|arg| arg == "--tray"),
        std::env::args_os().any(|arg| arg == "--mixer"),
    ) {
        use windows::{
            Win32::UI::WindowsAndMessaging::*,
            core::{HSTRING, w},
        };
        unsafe {
            let _ = MessageBoxW(
                None,
                &HSTRING::from(format!("无法启动快捷设置。\n{err}")),
                w!("SwiftPane"),
                MB_ICONERROR,
            );
        }
    }
}
