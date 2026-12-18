//! Keep the Windows caption, system menu and resize grips owned by DWM.
use std::{ffi::c_void, mem::size_of};
use tao::{platform::windows::WindowExtWindows, window::Window};

pub const INK: (u8, u8, u8, u8) = (10, 24, 38, 255);
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWA_CAPTION_COLOR: u32 = 35;
const DWMWA_TEXT_COLOR: u32 = 36;

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(hwnd: isize, id: u32, data: *const c_void, size: u32) -> i32;
}

#[link(name = "uxtheme")]
unsafe extern "system" {
    fn SetWindowThemeAttribute(hwnd: isize, id: u32, data: *const c_void, size: u32) -> i32;
}

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    u32::from_le_bytes([r, g, b, 0])
}

pub fn blend(window: &Window) {
    let hwnd = window.hwnd();
    let size = size_of::<u32>() as u32;
    // Retain the accessible/task-switcher name. The page already draws the crest and title.
    const WTA_NONCLIENT: u32 = 1;
    const NO_CAPTION_OR_ICON: u32 = 1 | 2;
    let options = [NO_CAPTION_OR_ICON, NO_CAPTION_OR_ICON]; // WTA_OPTIONS flags and mask
    // SAFETY: the options contain exactly two DWORDs and live through the call.
    unsafe {
        SetWindowThemeAttribute(hwnd, WTA_NONCLIENT, options.as_ptr().cast(), size * 2);
    }
    for (id, value) in [
        (DWMWA_WINDOW_CORNER_PREFERENCE, 2), // DWMWCP_ROUND
        (DWMWA_BORDER_COLOR, rgb(48, 76, 88)),
        (DWMWA_CAPTION_COLOR, rgb(INK.0, INK.1, INK.2)),
        (DWMWA_TEXT_COLOR, rgb(172, 197, 207)),
    ] {
        // SAFETY: HWND and DWORD stay valid throughout this synchronous call.
        // Windows versions without the attribute keep their native styling.
        unsafe {
            DwmSetWindowAttribute(hwnd, id, (&value as *const u32).cast(), size);
        }
    }
}
