//! Win32 window fixups that Rune's plain overlay windows don't apply.
//!
//! `WindowOptions::overlay(display)` gives us `WS_EX_TOPMOST | WS_EX_TRANSPARENT |
//! WS_EX_LAYERED` and a transparent surface, which is most of what a game overlay
//! needs. Verified on Windows 11: it does **not** set `WS_EX_NOACTIVATE`/`WS_EX_TOOLWINDOW`,
//! and it leaves `WS_EX_APPWINDOW` on. Without those, clicking the overlay would pull
//! focus off the game and the window would show up in the taskbar and alt-tab.
//!
//! This is the one piece of platform work we still own. It is applied once, here, so
//! every window gets the same treatment.

#![cfg(windows)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rune::raw_window_handle::RawWindowHandle;
use rune::WindowHandle;

/// One of the interactive helper windows, each owned by its own hotkey and tray entry.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Helper {
    Notes,
    Whiteboard,
    Wheel,
    ClassPicker,
    Dock,
}

/// A registered helper window: its role, its Rune handle, and its raw HWND.
///
/// The HWND is captured on the UI thread when the window is created, because Rune's
/// [`WindowHandle::with_raw_handle`] only resolves there: from the overlay-placement
/// thread it returns an error, so every raw-Win32 call made through it silently did
/// nothing (the dock never moved, never became clickable, and never logged). Keeping the
/// HWND in the registry lets background threads do Win32 work without touching Rune.
#[derive(Clone)]
pub struct HelperWindow {
    pub kind: Helper,
    pub handle: WindowHandle,
    hwnd: isize,
}

impl HelperWindow {
    /// Register a helper, resolving its HWND now (call from `on_created`).
    pub fn new(kind: Helper, handle: WindowHandle) -> Self {
        let hwnd = hwnd_of(&handle).unwrap_or(0);
        Self { kind, handle, hwnd }
    }

    /// The raw HWND, or `None` when it could not be resolved at creation.
    fn raw(&self) -> Option<isize> {
        (self.hwnd != 0).then_some(self.hwnd)
    }
}

/// Handles of the helper windows, tagged by the helper they belong to.
pub type HelperWindows = Arc<Mutex<Vec<HelperWindow>>>;

/// A registered click-through overlay window with its raw HWND cached on creation.
///
/// Like [`HelperWindow`], caching the HWND on the UI thread inside `on_created` allows the
/// background `overlay-placement` thread to enforce Win32 styles, position, and topmost Z-order
/// without calling `WindowHandle::with_raw_handle` (which fails off the UI thread).
#[derive(Clone)]
pub struct OverlayWindow {
    pub handle: WindowHandle,
    hwnd: isize,
}

impl OverlayWindow {
    /// Register an overlay window, resolving its HWND now (call from `on_created`).
    pub fn new(handle: WindowHandle) -> Self {
        let hwnd = hwnd_of(&handle).unwrap_or(0);
        Self { handle, hwnd }
    }

    /// The raw HWND, or `None` when it could not be resolved at creation.
    pub fn raw(&self) -> Option<isize> {
        (self.hwnd != 0).then_some(self.hwnd)
    }
}

/// Handles of click-through overlay windows (`hud-composite`).
pub type OverlayWindows = Arc<Mutex<Vec<OverlayWindow>>>;

/// Show or hide one helper window. Other helpers are left exactly as they were.
pub fn set_helper_visible(handles: &HelperWindows, kind: Helper, visible: bool) {
    for entry in handles.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if entry.kind == kind {
            entry.handle.set_visible(visible);
        }
    }
}

/// Toggle click-through on one helper window (used by Notes checkbox lock mode).
pub fn set_helper_click_through(handles: &HelperWindows, kind: Helper, click_through: bool) {
    for entry in handles.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if entry.kind == kind {
            let _ = entry.handle.set_click_through(click_through);
        }
    }
}

/// Update click-through + non-activating Win32 overlay styles on a helper window without `ShowWindow`.
///
/// Intentionally avoids `WindowHandle::set_click_through`: winit's `set_cursor_hittest` runs
/// asynchronously on the UI thread, calls `ShowWindow(SW_SHOW)` (stealing game focus), and
/// rewrites `GWL_EXSTYLE` without `WS_EX_NOACTIVATE`/`WS_EX_TOOLWINDOW` or layered alpha.
pub fn set_helper_overlay_style(handles: &HelperWindows, kind: Helper, click_through: bool) {
    for entry in handles.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if entry.kind == kind {
            if let Some(hwnd) = entry.raw() {
                enforce_overlay_styles(hwnd, click_through);
            }
        }
    }
}

/// Re-assert a helper's Win32 overlay styles without asking Rune to apply its window
/// options again.
///
/// Rune applies those options after `on_created`, which silently drops `NOACTIVATE`,
/// `TOOLWINDOW` and `TRANSPARENT`. A helper that is moved or resized while the game runs
/// (the dock) therefore turns back into an activatable, click-swallowing window. The
/// placement loop calls this on every tick, which is cheap because
/// [`enforce_overlay_styles`] only touches the window when something differs.
pub fn enforce_helper_overlay_style(handles: &HelperWindows, kind: Helper, click_through: bool) {
    for entry in handles.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if entry.kind == kind {
            if let Some(hwnd) = entry.raw() {
                enforce_overlay_styles(hwnd, click_through);
            }
        }
    }
}

/// Whether at least one window handle is registered for `kind`.
pub fn has_helper(handles: &HelperWindows, kind: Helper) -> bool {
    handles
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|entry| entry.kind == kind)
}

/// Diagnostic summary of a live Win32 window (bounds, visibility, exstyle, alpha).
pub fn overlay_diag(hwnd: isize) -> String {
    let mut wr = GameRect::default();
    let mut cr = GameRect::default();
    let mut key: u32 = 0;
    let mut alpha: u8 = 0;
    let mut flags: u32 = 0;
    // SAFETY: read-only queries on a live window owned by this process.
    let (vis, ex, lwa_ok) = unsafe {
        let _ = GetWindowRect(hwnd, &mut wr);
        let _ = GetClientRect(hwnd, &mut cr);
        let vis = IsWindowVisible(hwnd) != 0;
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let lwa_ok = GetLayeredWindowAttributes(hwnd, &mut key, &mut alpha, &mut flags) != 0;
        (vis, ex, lwa_ok)
    };
    format!(
        "hwnd=0x{hwnd:X} vis={vis} wr=({},{},{}x{}) cr={}x{} ex=0x{ex:08X} lwa=({lwa_ok},a={alpha},f=0x{flags:X})",
        wr.left,
        wr.top,
        wr.right - wr.left,
        wr.bottom - wr.top,
        cr.right - cr.left,
        cr.bottom - cr.top,
    )
}

/// Diagnostic summary of a helper window's live Win32 state (bounds, visibility, exstyle, alpha).
pub fn helper_diag(handles: &HelperWindows, kind: Helper) -> Option<String> {
    for entry in handles.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if entry.kind == kind {
            if let Some(hwnd) = entry.raw() {
                return Some(overlay_diag(hwnd));
            }
        }
    }
    None
}

/// Actual Win32 desktop pixel bounds `(left, top, right, bottom)` of a helper window.
pub fn helper_window_rect(handles: &HelperWindows, kind: Helper) -> Option<(i32, i32, i32, i32)> {
    for entry in handles.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if entry.kind == kind {
            if let Some(hwnd) = entry.raw() {
                let mut rect = GameRect::default();
                // SAFETY: `GetWindowRect` writes to the valid `GameRect` struct.
                if unsafe { GetWindowRect(hwnd, &mut rect) } != 0 {
                    return Some((rect.left, rect.top, rect.right, rect.bottom));
                }
            }
        }
    }
    None
}

/// True if a helper window currently owns foreground focus.
pub fn helper_is_foreground(handles: &HelperWindows, kind: Helper) -> bool {
    // SAFETY: reading the foreground window handle is a process-wide query.
    let fg = unsafe { GetForegroundWindow() };
    if fg == 0 {
        return false;
    }
    handles
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|entry| entry.kind == kind && entry.raw() == Some(fg))
}

/// Move and resize a helper window atomically in physical desktop pixels.
///
/// Uses the HWND captured at creation rather than `WindowHandle::resize_instant`, for two
/// reasons. Rune's own resize path is UI-thread-only in practice and, more visibly, winit
/// adjusts a requested inner size for a window frame that these borderless windows do not
/// actually have — asking for 84x28 produced a 100x67 client area, so the dock became an
/// invisible click-blocker 16x39 points larger than its card. `SetWindowPos` sets the exact
/// outer rectangle (which equals the client area here) without activating the window.
pub fn set_helper_bounds_noactivate(
    handles: &HelperWindows,
    kind: Helper,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    const SWP_NOACTIVATE: u32 = 0x0010;
    for entry in handles.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if entry.kind == kind {
            if let Some(hwnd) = entry.raw() {
                // SAFETY: live window owned by this process; `SWP_NOACTIVATE` preserves
                // foreground focus on Path of Exile 2 while `WM_SIZE` updates the swapchain.
                unsafe {
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        x,
                        y,
                        w.max(1),
                        h.max(1),
                        SWP_NOACTIVATE,
                    );
                }
            }
        }
    }
}

/// Resize a helper window immediately without activating it.
pub fn set_helper_size(handles: &HelperWindows, kind: Helper, size: (f32, f32)) {
    for entry in handles.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if entry.kind == kind {
            entry.handle.resize_instant(size);
        }
    }
}

/// DPI scale factor for a helper window (`1.0` when unavailable or headless).
pub fn helper_scale(handles: &HelperWindows, kind: Helper) -> f32 {
    for entry in handles.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if entry.kind == kind {
            if let Some(hwnd) = entry.raw() {
                // SAFETY: `GetDpiForWindow` returns 96-based DPI for a live window handle, or 0.
                let dpi = unsafe { GetDpiForWindow(hwnd) };
                if dpi > 0 {
                    return dpi as f32 / 96.0;
                }
            }
        }
    }
    1.0
}

/// Re-assert topmost Z-order for a live window without changing size, position, or activation.
pub fn raise_hwnd_topmost(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    // SAFETY: live window owned by this process; `SWP_NOACTIVATE` preserves focus.
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Move an overlay window in physical pixels and keep it topmost without activating it.
pub fn position_overlay_noactivate(hwnd: isize, x: i32, y: i32) {
    if hwnd == 0 {
        return;
    }
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOACTIVATE: u32 = 0x0010;
    // SAFETY: live window owned by this process; `SWP_NOACTIVATE` preserves foreground focus.
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// True when any physical Alt key is currently held down.
pub fn alt_key_down() -> bool {
    const VK_MENU: i32 = 0x12;
    const VK_LMENU: i32 = 0xA4;
    const VK_RMENU: i32 = 0xA5;
    // SAFETY: querying key state is always safe.
    unsafe {
        (GetAsyncKeyState(VK_MENU) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(VK_LMENU) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(VK_RMENU) as u16 & 0x8000) != 0
    }
}

/// Re-assert topmost Z-order for a helper window without changing size, position, or activation.
pub fn raise_helper_topmost(handles: &HelperWindows, kind: Helper) {
    for entry in handles.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if entry.kind == kind {
            if let Some(hwnd) = entry.raw() {
                raise_hwnd_topmost(hwnd);
            }
        }
    }
}

/// Flip a helper's flag and its window together, returning the new state.
///
/// Both halves matter: the hotkey path reads the flag to decide what the *next* press
/// means, and the tray menu marks it, so neither can be left behind.
pub fn toggle_helper(handles: &HelperWindows, kind: Helper, flag: &Arc<AtomicBool>) -> bool {
    let next = !flag.load(Ordering::Relaxed);
    flag.store(next, Ordering::Relaxed);
    set_helper_visible(handles, kind, next);
    next
}
const GWL_EXSTYLE: i32 = -20;
const WS_EX_TOPMOST: isize = 0x0000_0008;
const WS_EX_TRANSPARENT: isize = 0x0000_0020;
const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
const WS_EX_APPWINDOW: isize = 0x0004_0000;
const WS_EX_LAYERED: isize = 0x0008_0000;
const WS_EX_NOACTIVATE: isize = 0x0800_0000;
const HWND_TOPMOST: isize = -1;
const LWA_ALPHA: u32 = 0x0000_0002;

/// Guarantee Win32 non-activating overlay styles (`TOOLWINDOW | NOACTIVATE | TOPMOST | LAYERED`)
/// and toggle only `WS_EX_TRANSPARENT` with `click_through`, without calling `ShowWindow` or
/// stripping `WS_EX_LAYERED` from a DirectComposition (`WS_EX_NOREDIRECTIONBITMAP`) surface.
pub fn enforce_overlay_styles(hwnd: isize, click_through: bool) {
    if hwnd == 0 {
        return;
    }
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;
    // SAFETY: updating extended window styles on a window owned by this process with SWP_NOACTIVATE.
    unsafe {
        let before = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        // Keep WS_EX_LAYERED permanently set on DirectComposition overlay windows (matching Rune's
        // own OverlayWindow): toggling WS_EX_LAYERED off/on can leave DWM refusing to compose the
        // swapchain. Click-through is controlled solely by WS_EX_TRANSPARENT.
        let mut after = (before
            | WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE
            | WS_EX_TOPMOST
            | WS_EX_LAYERED)
            & !WS_EX_APPWINDOW;
        if click_through {
            after |= WS_EX_TRANSPARENT;
        } else {
            after &= !WS_EX_TRANSPARENT;
        }
        let style_changed = after != before;
        if style_changed {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, after);
        }
        // Windows 11 DWM leaves a WS_EX_LAYERED DirectComposition surface completely invisible
        // until layered attributes are initialized with opaque alpha (255). Verify on every style
        // change or if layered attributes are missing/non-opaque.
        let mut key: u32 = 0;
        let mut alpha: u8 = 0;
        let mut flags: u32 = 0;
        let lwa_valid = GetLayeredWindowAttributes(hwnd, &mut key, &mut alpha, &mut flags) != 0
            && (flags & LWA_ALPHA) != 0
            && alpha == 255;
        if style_changed || !lwa_valid {
            let _ = SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: isize, index: i32, value: isize) -> isize;
    fn GetDpiForWindow(hwnd: isize) -> u32;
}

/// A device context. Declared against the same handle type as `capture.rs`, because
/// two signatures for one symbol is exactly the kind of drift `clashing_extern_declarations`
/// exists to catch.
type Hdc = *mut core::ffi::c_void;

#[link(name = "user32")]
unsafe extern "system" {
    fn GetDC(hwnd: isize) -> Hdc;
    fn ReleaseDC(hwnd: isize, dc: Hdc) -> i32;
    fn SetProcessDpiAwarenessContext(context: isize) -> i32;
    fn GetThreadDpiAwarenessContext() -> isize;
    fn GetAwarenessFromDpiAwarenessContext(context: isize) -> i32;
}

/// Ask Windows not to bitmap-scale this process on a scaled display.
///
/// Without this the app is DPI-unaware: at 125% Windows enlarges the rendered window into
/// a blurry bitmap and the game-window maths would be off. Per-monitor V2 lets the UI
/// framework read the real scale. Best-effort: a process that already declares awareness
/// (or an older Windows) simply keeps what it has.
pub fn enable_dpi_awareness() {
    // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2
    const PER_MONITOR_AWARE_V2: isize = -4;
    // SAFETY: constant argument, no memory involved; must run before any window exists.
    unsafe {
        SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2);
    }
}

/// The process's effective DPI awareness, in words.
fn dpi_awareness() -> &'static str {
    // SAFETY: both calls are pure queries of the calling thread's context.
    unsafe {
        let context = GetThreadDpiAwarenessContext();
        match GetAwarenessFromDpiAwarenessContext(context) {
            0 => "unaware",
            1 => "system aware",
            2 => "per-monitor aware",
            _ => "unknown",
        }
    }
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn GetDeviceCaps(dc: isize, index: i32) -> i32;
}

/// The primary display's DPI scale: `1.0` at 96 DPI, `1.25` at 120 DPI.
///
/// Rune lays the overlay out in points; `GetSystemMetrics` reports pixels. Every
/// right- or bottom-anchored card needs this factor to stay inside the screen.
pub fn primary_dpi_scale() -> f32 {
    const LOGPIXELSX: i32 = 88;
    // SAFETY: a null window means the screen DC, released below on the same thread.
    unsafe {
        let dc = GetDC(0);
        if dc.is_null() {
            return 1.0;
        }
        let dpi = GetDeviceCaps(dc as isize, LOGPIXELSX);
        ReleaseDC(0, dc);
        if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 }
    }
}

/// The desktop's DPI and the scale Windows is applying, e.g. `96 DPI (100%)`.
///
/// This is what the overlay maths assumes: the game window and the display are measured
/// in physical pixels, so a scaled display is reported rather than guessed at.
pub fn display_scale() -> String {
    const LOGPIXELSX: i32 = 88;
    // SAFETY: a null window means the screen DC, which always exists; it is released
    // below on the same thread.
    unsafe {
        let dc = GetDC(0);
        if dc.is_null() {
            return "unknown".to_string();
        }
        let dpi = GetDeviceCaps(dc as isize, LOGPIXELSX);
        ReleaseDC(0, dc);
        if dpi <= 0 {
            return "unknown".to_string();
        }
        format!("{dpi} DPI ({}%) · {}", dpi * 100 / 96, dpi_awareness())
    }
}
/// Attach to the console that launched this process, when there is one.
///
/// The shipped binary is a GUI-subsystem app, so `println!` has nowhere to go when it is
/// run from a terminal with `--audit-log` or `--ocr`. Attaching is best-effort: a
/// double-click has no parent console and the call simply fails.
pub fn attach_parent_console() {
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    // SAFETY: plain kernel32 call with a constant argument.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// Keep a window out of the taskbar and Alt-Tab.
///
/// `make_nonactivating` does this once at creation, but winit re-applies its own ex-style
/// whenever the window is shown, which put a taskbar button back for every overlay. The
/// placement loop calls this after each show so ten overlays never read as ten windows.
#[allow(dead_code)]
pub fn hide_from_switcher(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;
    // SAFETY: style bits on a live top-level window this process owns; the second call
    // makes the change take effect for the shell instead of waiting for a re-show.
    unsafe {
        let before = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let after = (before | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) & !WS_EX_APPWINDOW;
        if after != before {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, after);
        }
        SetWindowPos(
            hwnd,
            0,
            0,
            0,
            0,
            0,
            SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// Give the window an OS title.
///
/// Rune's custom title bar leaves the OS title empty, which makes the window unlabelled
/// in the taskbar and unfindable by `instance::focus_existing`.
pub fn set_window_title(hwnd: isize, title: &str) {
    if hwnd == 0 {
        return;
    }
    let mut wide: Vec<u16> = title.encode_utf16().collect();
    wide.push(0);
    // SAFETY: the string is NUL-terminated and outlives the call.
    unsafe {
        SetWindowTextW(hwnd, wide.as_ptr());
    }
}

/// Restore a window if it was minimised, then bring it to the front.
///
/// `set_visible(true)` makes a hidden window appear but does not focus it, and a window
/// that appears behind the game is the same as not appearing at all.
pub fn show_and_focus(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    // SAFETY: plain user32 calls on a window handle this process owns.
    unsafe {
        const SW_RESTORE: i32 = 9;
        ShowWindow(hwnd, SW_RESTORE);
        SetForegroundWindow(hwnd);
    }
}

/// The HWND behind a Rune window, on Windows.
pub fn hwnd_of(window: &WindowHandle) -> Option<isize> {
    window
        .with_raw_handle(|h| match h.as_raw() {
            RawWindowHandle::Win32(w) => Some(w.hwnd.get() as isize),
            _ => None,
        })
        .ok()
        .flatten()
}

/// Stamp a freshly created overlay window as a non-activating tool window.
///
/// Returns the HWND and the extended style before/after, for the log.
pub fn make_nonactivating(window: &WindowHandle) -> Option<(isize, isize, isize)> {
    let hwnd = hwnd_of(window)?;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;
    // SAFETY: reading and writing a style word on a live top-level window we own.
    unsafe {
        let before = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let after = (before | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, after);
        if (after & WS_EX_LAYERED) != 0 {
            let _ = SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
        }
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        Some((hwnd, before, after))
    }
}

// ------------------------------------------------------------------ game window

#[repr(C)]
#[derive(Default)]
struct GameRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Default)]
struct GamePoint {
    x: i32,
    y: i32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(callback: unsafe extern "system" fn(isize, isize) -> i32, lparam: isize) -> i32;
    fn GetWindowTextW(hwnd: isize, buffer: *mut u16, max: i32) -> i32;
    fn GetClassNameW(hwnd: isize, buffer: *mut u16, max: i32) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn ShowWindow(hwnd: isize, command: i32) -> i32;
    fn AttachConsole(process_id: u32) -> i32;
    fn SetForegroundWindow(hwnd: isize) -> i32;
    fn SetWindowTextW(hwnd: isize, text: *const u16) -> i32;
    fn SetLayeredWindowAttributes(hwnd: isize, cr_key: u32, b_alpha: u8, dw_flags: u32) -> i32;
    fn GetLayeredWindowAttributes(
        hwnd: isize,
        cr_key: *mut u32,
        b_alpha: *mut u8,
        dw_flags: *mut u32,
    ) -> i32;
    fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn GetClientRect(hwnd: isize, rect: *mut GameRect) -> i32;
    fn GetWindowRect(hwnd: isize, rect: *mut GameRect) -> i32;
    fn ClientToScreen(hwnd: isize, point: *mut GamePoint) -> i32;
    fn GetCursorPos(point: *mut [i32; 2]) -> i32;
    fn GetForegroundWindow() -> isize;
    #[allow(dead_code)] // used by the window-probe test
    fn GetShellWindow() -> isize;
    fn GetAncestor(hwnd: isize, flags: u32) -> isize;
    fn GetWindowThreadProcessId(hwnd: isize, process_id: *mut u32) -> u32;
    fn GetAsyncKeyState(vkey: i32) -> i16;
    fn MapVirtualKeyW(code: u32, map_type: u32) -> u32;
    fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> isize;
    fn QueryFullProcessImageNameW(
        process: isize,
        flags: u32,
        exe_name: *mut u16,
        size: *mut u32,
    ) -> i32;
}

const GA_ROOT: u32 = 2;

/// `PROCESS_QUERY_LIMITED_INFORMATION`: enough to read the image path, even for a
/// higher-integrity process, without asking for rights the app does not need.
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

struct GameSearch {
    hwnd: isize,
    best: Option<(i32, i32, i32, i32)>,
    area: i64,
    exact: bool,
}

fn window_text(hwnd: isize) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: reading a window title into a stack buffer of known capacity.
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

fn window_class(hwnd: isize) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: reading a window class name into a stack buffer of known capacity.
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

/// The game's own window class: the one identity a browser cannot borrow.
fn is_game_window_class(class_name: &str) -> bool {
    class_name == "POEWindowClass"
}

/// Whether a window title merely *mentions* the game.
///
/// Title text alone is never proof. A YouTube tab, a video player, or a File Explorer
/// folder named "Path of Exile 2" uses the same text, and every Chromium browser uses
/// the same `Chrome_WidgetWin_1` window class. This must be combined with
/// [`title_fallback_is_game`], which asks Windows who owns the window.
fn is_fallback_game_title(title: &str) -> bool {
    title.contains("Path of Exile 2") && !title.contains("Edgar")
}

/// Whether an executable path names the Path of Exile 2 client.
///
/// Steam ships `PathOfExileSteam.exe` / `PathOfExile_x64Steam.exe`; the standalone
/// clients use `PathOfExile.exe`, `PathOfExile_x64.exe` or `PathOfExile2.exe`.
fn is_game_process_path(image: &str) -> bool {
    let file = image
        .rsplit(|c| c == '\\' || c == '/')
        .next()
        .unwrap_or(image)
        .to_ascii_lowercase();
    file.starts_with("pathofexile") && file.ends_with(".exe")
}

/// A title fallback is accepted only when the owning process is the game itself.
fn title_fallback_is_game(title: &str, process_image: Option<&str>) -> bool {
    is_fallback_game_title(title) && process_image.is_some_and(is_game_process_path)
}

/// Full path of the executable that owns `hwnd`, when Windows lets us read it.
fn window_process_image(hwnd: isize) -> Option<String> {
    let mut process_id = 0u32;
    // SAFETY: reading the owning process id of a live window.
    unsafe { GetWindowThreadProcessId(hwnd, &mut process_id) };
    if process_id == 0 {
        return None;
    }
    // SAFETY: opening the process for a read-only query; the handle is closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process == 0 {
        return None;
    }
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: `buffer` and `length` describe the same stack allocation.
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length) };
    // SAFETY: closing a handle this function opened.
    unsafe { CloseHandle(process) };
    if ok == 0 || length == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}

/// The title fallback, gated on the owning process. The process query only runs when
/// the title looks like the game, so ordinary windows cost nothing.
fn is_fallback_game_window(hwnd: isize, title: &str) -> bool {
    is_fallback_game_title(title)
        && title_fallback_is_game(title, window_process_image(hwnd).as_deref())
}

fn is_game_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let class_name = window_class(hwnd);
    let title = window_text(hwnd);
    is_game_window_class(&class_name) || is_fallback_game_window(hwnd, &title)
}

/// Class and window title for a live window handle.
pub fn window_info(hwnd: isize) -> (String, String) {
    if hwnd == 0 {
        return (String::new(), String::new());
    }
    (window_class(hwnd), window_text(hwnd))
}

/// Foreground HWND, class name, and title for diagnostics.
pub fn foreground_window_info() -> (isize, String, String) {
    // SAFETY: querying foreground HWND and reading its metadata.
    let fg = unsafe { GetForegroundWindow() };
    let (class, title) = window_info(fg);
    (fg, class, title)
}

unsafe extern "system" fn find_game_window(hwnd: isize, lparam: isize) -> i32 {
    // SAFETY: `lparam` is the `GameSearch` from `game_window`, alive for the call.
    let search = unsafe { &mut *(lparam as *mut GameSearch) };
    if unsafe { IsWindowVisible(hwnd) } == 0 || unsafe { IsIconic(hwnd) } != 0 {
        return 1;
    }
    let class_name = window_class(hwnd);
    let title = window_text(hwnd);
    let exact = is_game_window_class(&class_name);
    if !exact && (search.exact || !is_fallback_game_window(hwnd, &title)) {
        return 1;
    }
    let mut client = GameRect::default();
    if unsafe { GetClientRect(hwnd, &mut client) } == 0 {
        return 1;
    }
    let width = client.right - client.left;
    let height = client.bottom - client.top;
    if width <= 0 || height <= 0 {
        return 1;
    }
    let area = i64::from(width) * i64::from(height);
    if !(exact && !search.exact) && area <= search.area {
        return 1;
    }
    let mut origin = GamePoint::default();
    if unsafe { ClientToScreen(hwnd, &mut origin) } == 0 {
        return 1;
    }
    search.best = Some((origin.x, origin.y, width, height));
    search.hwnd = hwnd;
    search.area = area;
    search.exact = exact;
    1
}

/// Current pointer position in desktop pixels.
pub fn cursor_pos() -> Option<(i32, i32)> {
    let mut pt = [0i32; 2];
    // SAFETY: `GetCursorPos` writes to the 2-element `POINT`-layout array.
    if unsafe { GetCursorPos(&mut pt) } != 0 {
        Some((pt[0], pt[1]))
    } else {
        None
    }
}

/// The game's window and client rectangle in desktop pixels, when it is up.
pub fn game_window() -> Option<(isize, i32, i32, i32, i32)> {
    let mut search = GameSearch { hwnd: 0, best: None, area: 0, exact: false };
    // SAFETY: the callback only touches the search value passed to it.
    unsafe {
        EnumWindows(find_game_window, &mut search as *mut GameSearch as isize);
    }
    search.best.map(|(x, y, w, h)| (search.hwnd, x, y, w, h))
}

/// Fast O(1) check for whether the foreground window belongs to Path of Exile 2.
pub fn foreground_is_game() -> bool {
    // SAFETY: reading the foreground window and its root; both are process-wide queries.
    unsafe {
        let fg = GetForegroundWindow();
        if fg == 0 {
            return false;
        }
        let root = GetAncestor(fg, GA_ROOT);
        let target = if root != 0 { root } else { fg };
        is_game_window(target) || is_game_window(fg)
    }
}

/// Focus the Path of Exile 2 window (restoring it if minimized) and verify foreground focus.
pub fn focus_game_window() -> bool {
    let Some((hwnd, ..)) = game_window() else {
        return false;
    };
    const SW_RESTORE: i32 = 9;
    // SAFETY: restoring and focusing the located game window.
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
    std::thread::sleep(std::time::Duration::from_millis(80));
    foreground_is_game()
}

/// Whether the game (or a child of it) currently owns keyboard focus.
pub fn game_is_foreground(game: isize) -> bool {
    if game == 0 {
        return false;
    }
    // SAFETY: reading the foreground window and its root; both are process-wide.
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground == 0 {
            return false;
        }
        foreground == game || GetAncestor(foreground, GA_ROOT) == game
    }
}

// ------------------------------------------------------------------ app icon

// ------------------------------------------------------------------ app icon

const WM_SETICON: u32 = 0x0080;
const ICON_SMALL: usize = 0;
const ICON_BIG: usize = 1;

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateIconFromResourceEx(
        presbits: *const u8,
        dw_res_size: u32,
        f_icon: i32,
        dw_ver: u32,
        cx: u32,
        cy: u32,
        flags: u32,
    ) -> isize;
    fn SendMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
}

const APP_ICON: &[u8] = include_bytes!("../assets/app.ico");

fn le_u16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn le_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// Pick the closest image in an ICO directory, returning its bytes and size.
fn icon_image(bytes: &[u8], wanted: u32) -> Option<(&[u8], u32, u32)> {
    if bytes.len() < 6 || le_u16(bytes, 0) != 0 || le_u16(bytes, 2) != 1 {
        return None;
    }
    let count = le_u16(bytes, 4) as usize;
    let mut best = None;
    let mut best_diff = u32::MAX;
    for i in 0..count {
        let entry = 6 + i * 16;
        if entry + 16 > bytes.len() {
            break;
        }
        let w = if bytes[entry] == 0 { 256 } else { bytes[entry] as u32 };
        let h = if bytes[entry + 1] == 0 { 256 } else { bytes[entry + 1] as u32 };
        let size = le_u32(bytes, entry + 8) as usize;
        let start = le_u32(bytes, entry + 12) as usize;
        let Some(end) = start.checked_add(size) else { continue };
        if end > bytes.len() {
            continue;
        }
        let diff = w.abs_diff(wanted);
        if diff < best_diff {
            best_diff = diff;
            best = Some((&bytes[start..end], w, h));
        }
    }
    best
}

/// A branded HICON from the embedded ICO, for a window or the tray.
pub fn app_icon(size: u32) -> isize {
    let Some((image, w, h)) = icon_image(APP_ICON, size) else {
        return 0;
    };
    // SAFETY: the image bytes live for the whole program; Windows copies them.
    unsafe {
        CreateIconFromResourceEx(image.as_ptr(), image.len() as u32, 1, 0x0003_0000, w, h, 0)
    }
}

/// Give the window its titlebar/taskbar icons. The HICONs live for the window's lifetime.
pub fn set_window_icon(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let mut set = false;
    let small = app_icon(32);
    if small != 0 {
        unsafe {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL, small);
        }
        set = true;
    }
    let big = app_icon(128);
    if big != 0 {
        unsafe {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG, big);
        }
        set = true;
    }
    set
}

// ------------------------------------------------------------------ clipboard

const CF_UNICODETEXT: u32 = 13;
const GMEM_MOVEABLE: u32 = 0x0002;

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(owner: isize) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, mem: isize) -> isize;
    #[allow(dead_code)]
    fn GetClipboardData(format: u32) -> isize;
    #[allow(dead_code)]
    fn IsClipboardFormatAvailable(format: u32) -> i32;
}

const MOUSEEVENTF_WHEEL: u32 = 0x0800;
const WHEEL_DELTA: i32 = 120;

#[link(name = "user32")]
unsafe extern "system" {
    fn mouse_event(flags: u32, dx: u32, dy: u32, data: u32, extra: usize);
}

/// Send a single wheel notch (negative = down, positive = up) to the focused window.
pub fn scroll(notches: i32) {
    if notches == 0 {
        return;
    }
    let step = if notches > 0 { WHEEL_DELTA } else { -WHEEL_DELTA };
    // SAFETY: synthesising one wheel event; no target memory is touched.
    unsafe { mouse_event(MOUSEEVENTF_WHEEL, 0, 0, step as u32, 0) };
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> isize;
    fn GlobalLock(mem: isize) -> *mut core::ffi::c_void;
    fn GlobalUnlock(mem: isize) -> i32;
    fn GlobalSize(mem: isize) -> usize;
    fn GlobalFree(mem: isize) -> isize;
    fn GetLastError() -> u32;
    fn GetCurrentProcess() -> isize;
    fn CloseHandle(handle: isize) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: isize, access: u32, token: *mut isize) -> i32;
    fn GetTokenInformation(
        token: isize,
        class: u32,
        info: *mut core::ffi::c_void,
        len: u32,
        ret_len: *mut u32,
    ) -> i32;
}

/// Whether the current process has an elevated (Administrator) token.
pub fn is_process_elevated() -> Option<bool> {
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_ELEVATION: u32 = 20;
    let mut token: isize = 0;
    // SAFETY: querying the current process token for TokenElevation and closing the handle.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 || token == 0 {
            return None;
        }
        let mut elevated: u32 = 0;
        let mut ret_len: u32 = 0;
        let ok = GetTokenInformation(
            token,
            TOKEN_ELEVATION,
            (&mut elevated as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
            &mut ret_len,
        );
        CloseHandle(token);
        if ok == 0 { None } else { Some(elevated != 0) }
    }
}

fn open_clipboard_with_retry() -> bool {
    for attempt in 0..5 {
        // SAFETY: opening the Win32 clipboard cleanly; retried briefly if held by another app.
        if unsafe { OpenClipboard(0) } != 0 {
            return true;
        }
        if attempt < 4 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    false
}

/// Put `text` on the clipboard.
///
/// Returns false when another process holds the clipboard, which is normal and
/// temporary — the caller should report it rather than retry in a tight loop.
pub fn copy_to_clipboard(text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();

    // SAFETY: standard clipboard sequence; the memory is handed to the clipboard
    // on success, and freed here on any failure.
    unsafe {
        if !open_clipboard_with_retry() {
            return false;
        }
        if EmptyClipboard() == 0 {
            CloseClipboard();
            return false;
        }
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if mem == 0 {
            CloseClipboard();
            return false;
        }
        let dst = GlobalLock(mem) as *mut u16;
        if dst.is_null() {
            GlobalFree(mem);
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        GlobalUnlock(mem);
        if SetClipboardData(CF_UNICODETEXT, mem) == 0 {
            GlobalFree(mem);
            CloseClipboard();
            return false;
        }
        CloseClipboard();
        true
    }
}

/// Read the clipboard as text, if it holds any.
#[allow(dead_code)] // used by tests today; the loot-filter import will read it
/// Empty the clipboard, so a failed `Ctrl+C` cannot be mistaken for a fresh copy.
///
/// The game only writes the clipboard when an item is hovered. Reading it back after a
/// blind `Ctrl+C` otherwise returns whatever was there from the last item, and the
/// overlay presents a stale item as the one under the pointer.
pub fn clear_clipboard() -> bool {
    // SAFETY: standard clipboard sequence, closing the handle on every path.
    unsafe {
        if OpenClipboard(0) == 0 {
            return false;
        }
        let emptied = EmptyClipboard() != 0;
        CloseClipboard();
        emptied
    }
}
pub fn read_clipboard() -> Option<String> {
    // SAFETY: read-only clipboard access, closing the handle on every path.
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 || OpenClipboard(0) == 0 {
            return None;
        }
        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle == 0 {
            CloseClipboard();
            return None;
        }
        let ptr = GlobalLock(handle) as *const u16;
        if ptr.is_null() {
            CloseClipboard();
            return None;
        }
        // The block belongs to whichever process published it and carries no promise of a
        // NUL, so the scan is bounded by the allocation itself; anything past it is not
        // text we can read.
        let cap = GlobalSize(handle) / 2;
        let mut len = 0usize;
        while len < cap && *ptr.add(len) != 0 {
            len += 1;
        }
        if len == cap {
            GlobalUnlock(handle);
            CloseClipboard();
            return None;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
        GlobalUnlock(handle);
        CloseClipboard();
        Some(text)
    }
}

const INPUT_KEYBOARD: u32 = 1;
const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const MAPVK_VK_TO_VSC: u32 = 0;

const VK_RETURN: u16 = 0x0D;
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_A: u16 = 0x41;
const VK_C: u16 = 0x43;
const VK_F: u16 = 0x46;
const VK_V: u16 = 0x56;
const VK_LSHIFT: u16 = 0xA0;
const VK_RSHIFT: u16 = 0xA1;
const VK_LCONTROL: u16 = 0xA2;
const VK_RCONTROL: u16 = 0xA3;
const VK_LMENU: u16 = 0xA4;
const VK_RMENU: u16 = 0xA5;

#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct MouseInput {
    dx: i32,
    dy: i32,
    mouse_data: u32,
    dw_flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct KeybdInput {
    w_vk: u16,
    w_scan: u16,
    dw_flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
#[allow(dead_code)]
union InputUnion {
    mi: MouseInput,
    ki: KeybdInput,
}

#[repr(C)]
struct Input {
    kind: u32,
    u: InputUnion,
}

fn send_key(vk: u16, down: bool) -> bool {
    // SAFETY: synthesising one keyboard `INPUT` event with hardware scan code via `SendInput`.
    unsafe {
        let scan = MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) as u16;
        let mut flags = if matches!(vk, VK_RCONTROL | VK_RMENU) {
            KEYEVENTF_EXTENDEDKEY
        } else {
            0
        };
        if !down {
            flags |= KEYEVENTF_KEYUP;
        }
        let input = Input {
            kind: INPUT_KEYBOARD,
            u: InputUnion {
                ki: KeybdInput {
                    w_vk: vk,
                    w_scan: scan,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        };
        let sent = SendInput(1, &input, std::mem::size_of::<Input>() as i32);
        if sent != 1 {
            let err = GetLastError();
            crate::log::line(format!(
                "input: SendInput failed for vk=0x{vk:02X} (err={err}; if PoE2 runs as Administrator, run Edgar as Administrator too)"
            ));
            return false;
        }
        true
    }
}

fn key_is_held(vk: u16) -> bool {
    // SAFETY: querying asynchronous key state is always safe.
    unsafe { (GetAsyncKeyState(i32::from(vk)) as u16 & 0x8000) != 0 }
}

/// Release physically held modifier keys so synthetic Enter/Ctrl+V/Ctrl+C/Ctrl+F
/// are not mangled into `Ctrl+Shift+Enter` or `Ctrl+Shift+V` when invoked from chords.
fn release_held_modifiers() {
    let mut released = false;
    for vk in [
        VK_LSHIFT,
        VK_RSHIFT,
        VK_LCONTROL,
        VK_RCONTROL,
        VK_LMENU,
        VK_RMENU,
    ] {
        if key_is_held(vk) {
            let _ = send_key(vk, false);
            released = true;
        }
    }
    for vk in [VK_SHIFT, VK_CONTROL, VK_MENU] {
        if key_is_held(vk) {
            let _ = send_key(vk, false);
            released = true;
        }
    }
    if released {
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
}

fn tap(vk: u16) -> bool {
    if !send_key(vk, true) {
        return false;
    }
    std::thread::sleep(std::time::Duration::from_millis(15));
    send_key(vk, false)
}

fn send_ctrl_chord(vk: u16) -> bool {
    if !send_key(VK_LCONTROL, true) {
        return false;
    }
    std::thread::sleep(std::time::Duration::from_millis(15));
    let down_ok = send_key(vk, true);
    std::thread::sleep(std::time::Duration::from_millis(15));
    let up_ok = send_key(vk, false);
    std::thread::sleep(std::time::Duration::from_millis(15));
    let ctrl_up_ok = send_key(VK_LCONTROL, false);
    down_ok && up_ok && ctrl_up_ok
}

fn send_paste_inner(replace_existing: bool) -> bool {
    if replace_existing {
        if !send_ctrl_chord(VK_A) {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    send_ctrl_chord(VK_V)
}

/// Ask the focused window to copy its selection (Ctrl+C).
///
/// The game puts the hovered item's text on the clipboard for this. That is the
/// whole of M3 tier 0: exact structured text, no pixels involved.
pub fn send_copy() {
    release_held_modifiers();
    let _ = send_ctrl_chord(VK_C);
}

/// Send a chat command: open the chat box, paste the text, submit.
///
/// Keystrokes only — the paste uses the clipboard, so no per-character synthesis and
/// no keyboard-layout dependence. Call this with the game focused; the hotkey path
/// does that for you.
pub fn send_chat(text: &str) -> bool {
    if text.trim().is_empty() || !copy_to_clipboard(text) {
        return false;
    }
    release_held_modifiers();
    // The game needs a frame between opening the box and receiving the paste.
    if !tap(VK_RETURN) {
        return false;
    }
    std::thread::sleep(std::time::Duration::from_millis(80));
    if !send_paste_inner(true) {
        return false;
    }
    std::thread::sleep(std::time::Duration::from_millis(60));
    tap(VK_RETURN)
}

/// Type Ctrl+A (optional) then Ctrl+V into whatever window has focus.
///
/// This is how a generated search reaches the game's search box: the user focuses
/// the field, the app pastes. No synthetic mouse clicks, no window messages into
/// the game process — just keystrokes, the same mechanism a keyboard uses.
pub fn send_paste(replace_existing: bool) {
    release_held_modifiers();
    let _ = send_paste_inner(replace_existing);
}

/// Focus the in-game stash/vendor search box (`Ctrl+F`) and paste `term`.
pub fn send_stash_search(term: &str) -> bool {
    let trimmed = term.trim();
    if trimmed.is_empty() || !copy_to_clipboard(trimmed) {
        return false;
    }
    release_held_modifiers();
    if !send_ctrl_chord(VK_F) {
        return false;
    }
    std::thread::sleep(std::time::Duration::from_millis(60));
    send_paste_inner(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The clipboard is global OS state: these tests must not run concurrently or
    /// they overwrite each other's value.
    static CLIPBOARD_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn send_input_struct_matches_win32_abi() {
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<Input>(), 40);
        #[cfg(target_pointer_width = "32")]
        assert_eq!(std::mem::size_of::<Input>(), 28);
    }

    #[test]
    fn game_window_matching_ignores_browsers_and_self() {
        assert!(is_game_window_class("POEWindowClass"));
        assert!(!is_game_window_class("Chrome_WidgetWin_1"));
        assert!(!is_game_window_class("Window Class"));
        // A title alone is never enough, even when it is exactly the game's name.
        assert!(is_fallback_game_title("Path of Exile 2"));
        assert!(!is_fallback_game_title("Edgar"));
        assert!(!title_fallback_is_game(
            "Path of Exile 2",
            Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe")
        ));
    }

    /// The logged bug: Helium is a Chromium browser, so its window class is the same
    /// `Chrome_WidgetWin_1` as Chrome's, and a YouTube tab titled "… Path of Exile 2 …"
    /// was adopted as the game. The overlay then followed the browser onto another
    /// monitor and stayed up with the game closed.
    #[test]
    fn a_browser_tab_about_the_game_is_not_the_game() {
        let title = "Lv1 to Map in 3:44 - ED/C+EF Infernalist(1.0 Prep For All Witch Builds)| Path of Exile 2 - YouTube - Helium";
        assert!(is_fallback_game_title(title), "the caption really does mention the game");
        assert!(!is_game_window_class("Chrome_WidgetWin_1"));
        assert!(!title_fallback_is_game(
            title,
            Some(r"C:\Program Files\Helium\helium.exe")
        ));
        assert!(
            !title_fallback_is_game(
                title,
                Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe")
            ),
            "a browser missing from an old suffix list must still be rejected"
        );
        assert!(
            !title_fallback_is_game(title, None),
            "an unreadable owner is not the game"
        );
        let steam =
            r"C:\Program Files (x86)\Steam\steamapps\common\Path of Exile 2\PathOfExileSteam.exe";
        assert!(title_fallback_is_game(title, Some(steam)));
    }

    #[test]
    fn the_game_client_process_names_are_recognised() {
        for image in [
            r"C:\Program Files (x86)\Steam\steamapps\common\Path of Exile 2\PathOfExileSteam.exe",
            r"D:\Games\Path of Exile 2\PathOfExile_x64Steam.exe",
            r"C:\Games\PathOfExile2.exe",
            r"C:\Games\PathOfExile.exe",
            r"C:\Games\PathOfExile_x64.exe",
        ] {
            assert!(is_game_process_path(image), "{image}");
        }
        for image in [
            r"C:\Program Files\Helium\helium.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files\Edgar\Edgar.exe",
            r"C:\Games\notpathofexile.exe",
        ] {
            assert!(!is_game_process_path(image), "{image}");
        }
    }

    /// Exercise the real Win32 path: owning pid, process handle, image name. The shell
    /// window is owned by Explorer, which is never the game, so it also proves the
    /// fallback would reject a desktop window that happened to mention the title.
    #[test]
    fn the_process_behind_a_window_can_be_read() {
        // SAFETY: a process-wide query with no arguments.
        let shell = unsafe { GetShellWindow() };
        if shell == 0 {
            // A service session has no interactive shell; there is nothing to observe.
            return;
        }
        let image = window_process_image(shell).expect("Explorer's image path is readable");
        assert!(
            image.to_ascii_lowercase().ends_with("explorer.exe"),
            "unexpected owner: {image}"
        );
        assert!(!is_game_process_path(&image));
    }

    #[test]
    fn clipboard_round_trips() {
        let _guard = CLIPBOARD_LOCK.lock().unwrap();
        // Exercises the real Win32 clipboard: if the FFI signatures or the
        // GlobalAlloc hand-off are wrong, this fails or corrupts the text.
        let value = format!("edgar-clipboard-test-{}", std::process::id());
        if !copy_to_clipboard(&value) {
            // Another process can hold the clipboard briefly; that is not our bug.
            eprintln!("clipboard busy, skipping round-trip assertion");
            return;
        }
        assert_eq!(read_clipboard().as_deref(), Some(value.as_str()));
    }

    #[test]
    fn clipboard_handles_non_ascii() {
        let _guard = CLIPBOARD_LOCK.lock().unwrap();
        let value = "Act 1 · Grelwood — \"y: m\"".to_string();
        if !copy_to_clipboard(&value) {
            return;
        }
        assert_eq!(read_clipboard().as_deref(), Some(value.as_str()));
    }
}
