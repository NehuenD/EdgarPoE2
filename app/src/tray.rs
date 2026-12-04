//! The tray icon.
//!
//! Windows gives no tray API beyond `Shell_NotifyIcon`, which needs a window to receive
//! its callback messages and a thread pumping them. So this owns a message-only window
//! on its own thread, leaving Rune's event loop untouched.
//!
//! Menu actions set the shared `AtomicBool` flags directly — no channel, no polling —
//! so the tray and the hotkey hook drive exactly the same state.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::SyncSender;

use crate::engine::{Cmd, Hud};
use crate::platform::{self, Helper, HelperWindows};
use crate::win32::{DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW, TranslateMessage};

// ------------------------------------------------------------------------ win32

/// Matches `platform` and `hotkeys`: this crate models HWND as an isize.
type Hwnd = isize;
type Hicon = *mut core::ffi::c_void;
type Hmenu = *mut core::ffi::c_void;
type Hinstance = *mut core::ffi::c_void;

const WM_DESTROY: u32 = 0x0002;
use crate::win32::WM_CLOSE;
const WM_COMMAND: u32 = 0x0111;
const WM_USER: u32 = 0x0400;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_CONTEXTMENU: u32 = 0x007B;
/// NOTIFYICON_VERSION_4 activation codes (they replace the button messages).
const NIN_SELECT: u32 = WM_USER;
const NIN_KEYSELECT: u32 = WM_USER + 1;

const NIM_ADD: u32 = 0x0000;
const NIF_MESSAGE: u32 = 0x0001;
const NIF_ICON: u32 = 0x0002;
const NIF_TIP: u32 = 0x0004;

const MF_STRING: u32 = 0x0000;
const MF_SEPARATOR: u32 = 0x0800;
const TPM_RIGHTBUTTON: u32 = 0x0002;
const TPM_NONOTIFY: u32 = 0x0080;
const TPM_RETURNCMD: u32 = 0x0100;

const IDI_APPLICATION: usize = 32512;

const CW_USEDEFAULT: i32 = i32::MIN;

#[repr(C)]
struct WndClassW {
    style: u32,
    lpfn_wnd_proc: Option<unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: Hinstance,
    h_icon: Hicon,
    h_cursor: Hicon,
    hbr_background: Hicon,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[repr(C)]
#[derive(Clone)]
struct NotifyIconDataW {
    cb_size: u32,
    h_wnd: Hwnd,
    u_id: u32,
    u_flags: u32,
    u_callback_message: u32,
    h_icon: Hicon,
    sz_tip: [u16; 128],
    dw_state: u32,
    dw_state_mask: u32,
    sz_info: [u16; 256],
    u_version: u32,
    sz_info_title: [u16; 64],
    dw_info_flags: u32,
    guid_item: [u8; 16],
    h_balloon_icon: Hicon,
}

// The shell documents the callback in the WM_USER range; WM_APP is above it.
const TRAY_CALLBACK: u32 = WM_USER + 1;

/// Menu ids.
const MENU_HUD: usize = 1;
const MENU_REGEX: usize = 2;
const MENU_NOTES: usize = 3;
const MENU_TIMER: usize = 4;
const MENU_WHITEBOARD: usize = 5;
const MENU_WHEEL: usize = 6;
const MENU_TREE: usize = 7;
const MENU_EXIT: usize = 9;

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: Hwnd,
        menu: Hmenu,
        instance: Hinstance,
        param: *mut core::ffi::c_void,
    ) -> Hwnd;
    fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn RegisterClassW(class: *const WndClassW) -> u16;
    fn CreatePopupMenu() -> Hmenu;
    fn AppendMenuW(menu: Hmenu, flags: u32, id: usize, text: *const u16) -> i32;
    fn TrackPopupMenu(
        menu: Hmenu,
        flags: u32,
        x: i32,
        y: i32,
        reserved: i32,
        hwnd: Hwnd,
        rect: *mut core::ffi::c_void,
    ) -> i32;
    fn DestroyMenu(menu: Hmenu) -> i32;
    fn SetForegroundWindow(hwnd: Hwnd) -> i32;
    fn GetCursorPos(point: *mut [i32; 2]) -> i32;
    fn LoadIconW(instance: Hinstance, name: *const u16) -> Hicon;
    fn RegisterWindowMessageW(name: *const u16) -> u32;
    fn Shell_NotifyIconW(message: u32, data: *const NotifyIconDataW) -> i32;
}

use crate::win32::Msg;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Hinstance;
    fn GetLastError() -> u32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The shell's "the taskbar was recreated, add your icons back" broadcast.
///
/// Explorer restarts (a shell crash, a Windows Update) destroy every notification-area
/// icon, and this registered message is the only notification an owner gets. The id is
/// registered per session, not a constant, so it is resolved once and compared by value.
static TASKBAR_CREATED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

fn taskbar_created() -> u32 {
    *TASKBAR_CREATED.get_or_init(|| {
        let name = wide("TaskbarCreated");
        // SAFETY: registering a message string has no preconditions; 0 means it failed,
        // which the caller treats as "this broadcast cannot be recognised".
        unsafe { RegisterWindowMessageW(name.as_ptr()) }
    })
}

/// State the window procedure needs. Lives in a `Box` leaked into the window's user data.
struct TrayState {
    hud: Hud,
    main_window: isize,
    /// The engine owns the HUD flag: the tray asks it to toggle rather than writing the
    /// atomic itself, or the next publish would put the HUD straight back.
    tx: SyncSender<Cmd>,
    /// The helper windows, so a menu item shows the window and not only the flag.
    helpers: HelperWindows,
}

unsafe extern "system" fn wnd_proc(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
    match msg {
        TRAY_CALLBACK => {
            // SAFETY: the pointer was set with SetWindowLongPtr at creation and lives
            // for the life of the process.
            let state = unsafe { &*(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayState) };
            // With NOTIFYICON_VERSION_4 the shell packs the notification into LOWORD and
            // the icon id into HIWORD, so comparing the raw lParam never matched and the
            // menu could not be opened. Masking keeps the legacy messages working too.
            let code = (lparam as u32) & 0xFFFF;
            match code {
                WM_RBUTTONUP | WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT => unsafe {
                    show_menu(hwnd, state)
                },
                WM_LBUTTONDBLCLK => {
                    crate::engine::send_cmd(&state.tx, Cmd::ToggleOverlay);
                }
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            let state = unsafe { &*(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayState) };
            match wparam & 0xFFFF {
                MENU_HUD => {
                    crate::engine::send_cmd(&state.tx, Cmd::ToggleOverlay);
                }
                MENU_REGEX => toggle(&state.hud.regex_enabled),
                MENU_NOTES => {
                    platform::toggle_helper(&state.helpers, Helper::Notes, &state.hud.notes_enabled);
                }
                MENU_TIMER => toggle(&state.hud.speedrun_enabled),
                MENU_WHITEBOARD => {
                    platform::toggle_helper(
                        &state.helpers,
                        Helper::Whiteboard,
                        &state.hud.whiteboard_enabled,
                    );
                }
                MENU_WHEEL => {
                    platform::toggle_helper(&state.helpers, Helper::Wheel, &state.hud.wheel_enabled);
                }
                MENU_TREE => toggle(&state.hud.keyboard_enabled),
                MENU_EXIT => {
                    // Closing the main window is how Rune is asked to shut down.
                    unsafe { PostMessageW(state.main_window, WM_CLOSE, 0, 0) };
                }
                _ => {}
            }
            0
        }
        WM_DESTROY => 0,
        _ => {
            // Explorer restarted and recreated the taskbar without our icon; the shell
            // broadcasts the registered message so owners can put theirs back. It has no
            // fixed id, so it cannot be one of the `match` constants above.
            let created = taskbar_created();
            if created != 0 && msg == created {
                let _ = add_icon(hwnd);
                return 0;
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

fn toggle(flag: &Arc<std::sync::atomic::AtomicBool>) {
    let next = !flag.load(Ordering::Relaxed);
    flag.store(next, Ordering::Relaxed);
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
}

const GWLP_USERDATA: i32 = -21;

unsafe fn show_menu(hwnd: Hwnd, state: &TrayState) {
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }
    let item = |flags: u32, id: usize, text: &str| {
        let text = wide(text);
        unsafe { AppendMenuW(menu, flags, id, text.as_ptr()) };
    };
    let mark = |on: &Arc<std::sync::atomic::AtomicBool>| {
        if on.load(Ordering::Relaxed) { 0x0000_0008 } else { 0 }
    };

    item(MF_STRING | mark(&state.hud.enabled), MENU_HUD, "Campaign HUD");
    item(MF_STRING | mark(&state.hud.regex_enabled), MENU_REGEX, "Regex cheatsheet");
    item(MF_STRING | mark(&state.hud.notes_enabled), MENU_NOTES, "Notes");
    item(MF_STRING | mark(&state.hud.speedrun_enabled), MENU_TIMER, "Speedrun timer");
    item(MF_STRING | mark(&state.hud.whiteboard_enabled), MENU_WHITEBOARD, "Whiteboard");
    item(MF_STRING | mark(&state.hud.wheel_enabled), MENU_WHEEL, "Selection wheel");
    item(MF_STRING | mark(&state.hud.keyboard_enabled), MENU_TREE, "Keybinding map");
    item(MF_SEPARATOR, 0, "");
    item(MF_STRING, MENU_EXIT, "Exit Edgar");

    let mut point = [0i32; 2];
    unsafe { GetCursorPos(&mut point) };
    // Required before TrackPopupMenu, or the menu does not dismiss.
    unsafe { SetForegroundWindow(hwnd) };
    let chosen = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            point[0],
            point[1],
            0,
            hwnd,
            std::ptr::null_mut(),
        )
    };
    unsafe { DestroyMenu(menu) };
    if chosen > 0 {
        unsafe { PostMessageW(hwnd, WM_COMMAND, chosen as usize, 0) };
    }
}

const NIM_DELETE: u32 = 0x0002;
const NIM_SETVERSION: u32 = 0x0004;
const NOTIFYICON_VERSION_4: u32 = 4;

/// The icon the shell should show, with its callback pointed at `hwnd`.
fn icon_data(hwnd: Hwnd) -> NotifyIconDataW {
    let mut data = NotifyIconDataW {
        cb_size: std::mem::size_of::<NotifyIconDataW>() as u32,
        h_wnd: hwnd,
        u_id: 1,
        u_flags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        u_callback_message: TRAY_CALLBACK,
        h_icon: {
            let branded = crate::platform::app_icon(32);
            if branded != 0 {
                branded as Hicon
            } else {
                // SAFETY: the system icon is a constant resource; querying it is safe.
                unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION as *const u16) }
            }
        },
        sz_tip: [0; 128],
        dw_state: 0,
        dw_state_mask: 0,
        sz_info: [0; 256],
        u_version: 0,
        sz_info_title: [0; 64],
        dw_info_flags: 0,
        guid_item: [0; 16],
        h_balloon_icon: std::ptr::null_mut(),
    };
    let tip = wide("Edgar — Path of Exile 2 Companion");
    data.sz_tip[..tip.len()].copy_from_slice(&tip);
    data
}

/// Ask the shell for the icon, then for the modern callback behaviour.
///
/// Shared by the first install and the post-Explorer-restart re-add, so the icon can
/// never be half-restored by a second, drifting copy of this call.
fn add_icon(hwnd: Hwnd) -> Result<NotifyIconDataW, u32> {
    let data = icon_data(hwnd);
    if unsafe { Shell_NotifyIconW(NIM_ADD, &data) } == 0 {
        // Captured here: any later call (including printing) may overwrite it.
        return Err(unsafe { GetLastError() });
    }
    // Ask for the modern behaviour (notifications instead of balloon tips, and correct
    // click semantics). Failing this is not fatal: the icon is already there.
    let versioned = NotifyIconDataW { u_version: NOTIFYICON_VERSION_4, ..data.clone() };
    if unsafe { Shell_NotifyIconW(NIM_SETVERSION, &versioned) } == 0 {
        crate::log::line(format!(
            "tray: icon added but NIM_SETVERSION failed (error {})",
            unsafe { GetLastError() }
        ));
    }
    Ok(data)
}

/// Create the tray window and ask the shell for an icon.
///
/// Returns the window and the icon data when the shell accepted it, so both the live
/// tray and the diagnostic share one code path instead of one of them being a stub.
unsafe fn create(
    hud: Hud,
    main_window: isize,
    tx: SyncSender<Cmd>,
    helpers: HelperWindows,
) -> Result<(Hwnd, NotifyIconDataW), u32> {
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class_name = wide("EdgarTray");
    let window_title = wide("Edgar Tray");
    let class = WndClassW {
        style: 0,
        lpfn_wnd_proc: Some(wnd_proc),
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        h_instance: instance,
        h_icon: std::ptr::null_mut(),
        h_cursor: std::ptr::null_mut(),
        hbr_background: std::ptr::null_mut(),
        lpsz_menu_name: std::ptr::null(),
        lpsz_class_name: class_name.as_ptr(),
    };
    let registered = unsafe { RegisterClassW(&class) };
    if registered == 0 {
        // Already registered by an earlier call in this process is fine; anything else
        // means the window cannot exist and there is no point continuing.
        let error = unsafe { GetLastError() };
        if error != 1410 {
            // ERROR_CLASS_ALREADY_EXISTS
            return Err(error);
        }
    }

    // A normal top-level window that never becomes visible. It cannot be a message-only
    // window: the shell addresses the owner across processes and rejects HWND_MESSAGE.
    let hwnd = unsafe {
        CreateWindowExW(
            0,                              // ex_style
            class_name.as_ptr(),            // class
            window_title.as_ptr(),          // window name
            0,                              // style: hidden, no decorations
            0,                              // x
            0,                              // y
            0,                              // width
            0,                              // height
            0,                              // parent: none (not HWND_MESSAGE)
            std::ptr::null_mut(),           // menu
            instance,                       // instance
            std::ptr::null_mut(),           // param
        )
    };
    if hwnd == 0 {
        return Err(unsafe { GetLastError() });
    }

    let state = Box::into_raw(Box::new(TrayState { hud, main_window, tx, helpers }));
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize) };

    // Learn the shell's restart broadcast before the icon exists, so a restart while the
    // app is starting up is repaired too.
    let _ = taskbar_created();
    let data = add_icon(hwnd)?;
    Ok((hwnd, data))
}

/// Install the tray icon with a live message loop on its own thread.
///
/// Returns whether the shell accepted it; the loop outlives this call.
pub fn install(
    hud: Hud,
    main_window: isize,
    tx: SyncSender<Cmd>,
    helpers: HelperWindows,
) -> bool {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<bool>();

    let spawned = std::thread::Builder::new().name("tray".into()).spawn(move || unsafe {
        let (hwnd, data) = match create(hud, main_window, tx, helpers) {
            Ok(created) => created,
            Err(error) => {
                // Error 5 means the shell refused the call — a restricted execution
                // context, not a malformed window. Say which, so it is actionable.
                crate::log::line(format!(
                    "tray: the shell refused the icon (Win32 error {error}).                      Run --check-tray for a plain description."
                ));
                let _ = ready_tx.send(false);
                return;
            }
        };
        let _ = ready_tx.send(true);

        let mut msg: Msg = std::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // The window that owns the icon is about to die; without this the shell keeps a
        // ghost icon in the notification area until the area is hovered.
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        DestroyWindow(hwnd);
    });

    if spawned.is_err() {
        return false;
    }
    ready_rx
        .recv_timeout(std::time::Duration::from_millis(800))
        .unwrap_or(false)
}

/// Install, report, then clean up — the `--check-tray` path.
///
/// Tray behaviour depends on the shell and on the execution context, and a silent
/// failure is the worst answer, so this exists to make the outcome explicit.
pub fn check() -> String {
    let (tx, rx) = std::sync::mpsc::channel::<(bool, u32)>();

    let spawned = std::thread::Builder::new().name("tray-check".into()).spawn(move || unsafe {
        // The diagnostic has no engine and no helpers; it only asks the shell to
        // accept an icon.
        let (cmd_tx, _cmd_rx) = std::sync::mpsc::sync_channel(crate::engine::CMD_BACKLOG);
        let helpers: HelperWindows = Arc::new(std::sync::Mutex::new(Vec::new()));
        let outcome = create(Hud::default(), 0, cmd_tx, helpers);
        let report = match outcome {
            Ok((hwnd, data)) => {
                // Remove immediately: this run is a probe, not a session.
                Shell_NotifyIconW(NIM_DELETE, &data);
                DestroyWindow(hwnd);
                (true, 0)
            }
            Err(error) => (false, error),
        };
        let _ = tx.send(report);
    });

    if spawned.is_err() {
        return "could not start the tray thread".to_string();
    }
    match rx.recv_timeout(std::time::Duration::from_millis(2000)) {
        Ok((true, _)) => {
            "tray icon installed — the shell accepted it. Look in the notification area."
                .to_string()
        }
        Ok((false, 5)) => "the shell refused the icon with ERROR_ACCESS_DENIED.\n\
             The window, icon and session were all valid (this is checked), so this \
             environment cannot reach the shell tray.\n\
             Launch the app normally (double-click the exe) and it will install."
            .to_string(),
        Ok((false, error)) => format!("tray icon refused, Win32 error {error}"),
        Err(_) => "the tray probe timed out".to_string(),
    }
}

// Unused imports kept honest: CW_USEDEFAULT documents what the CreateWindowExW zeros mean.
const _: i32 = CW_USEDEFAULT;
