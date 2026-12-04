//! Win32 types and entry points used by more than one module.
//!
//! These were originally declared separately in the hotkey hook and the tray, with
//! signatures that drifted apart (`HWND` as `isize` in one place and `*mut c_void` in the
//! other). Two declarations of one symbol with different types is undefined behaviour,
//! so the shared ones live here and both modules import them.

#![allow(non_snake_case)]

/// The message structure `GetMessageW` fills. Field order and padding match `MSG` on x64.
#[repr(C)]
pub struct Msg {
    pub hwnd: isize,
    pub message: u32,
    pub _pad: u32,
    pub wparam: usize,
    pub lparam: isize,
    pub time: u32,
    pub pt: [i32; 2],
    pub private: u32,
}

#[link(name = "user32")]
unsafe extern "system" {
    pub fn GetMessageW(msg: *mut Msg, window: isize, min: u32, max: u32) -> i32;
    pub fn TranslateMessage(msg: *const Msg) -> i32;
    pub fn DispatchMessageW(msg: *const Msg) -> isize;
    pub fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
    pub fn DestroyWindow(hwnd: isize) -> i32;
}

pub const WM_CLOSE: u32 = 0x0010;
