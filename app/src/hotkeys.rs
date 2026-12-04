//! Global hotkeys via three nets, so one keypress is enough.
//!
//! * `WH_KEYBOARD_LL` is the primary path: it fires regardless of focus and lets us
//!   swallow the key so the game does not also see it.
//! * `RegisterHotKey` mirrors the bind table as a second path. It is registered before
//!   the hook and kept on the hook's own thread; `claim_vk_fire` stops the two paths
//!   from dispatching the same press twice.
//! * A 10 ms `GetAsyncKeyState` poller is the third net, catching keys if the hook is
//!   bypassed.
//!
//! The hook proc does no I/O: diagnostics travel the channel, not the log file.
//!
//! The hard limit, learned the long way on a PoE2 machine: once the game takes
//! gameplay focus it stops delivering keyboard events to every other process — the
//! hook is never called, `WM_HOTKEY` never arrives, and that persists even after the
//! game loses focus, until the game exits. No hotkey implementation can see keys
//! through that. In-game control must come from somewhere else: the dock's clickable
//! TIMER strip, and the `Client.txt` auto-start/auto-split.
//!
//! The hook proc must ignore its own synthetic input (`LLKHF_INJECTED`), otherwise
//! our `keybd_event` calls would re-trigger hotkeys.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, OnceLock};

/// How many actions may wait for the adapter thread before one is dropped.
///
/// The hook proc runs inside Windows' input path: it must never block, so a full queue
/// drops the action — nobody gets a stalled keystroke — instead of growing memory
/// without bound.
pub const ACTION_BACKLOG: usize = 64;

/// Something the user asked for, delivered to the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    ToggleOverlay,
    /// Replay the current story card, or dismiss it while it is showing.
    LoreCue,
    ToggleRegexOverlay,
    NextStep,
    PrevStep,
    /// Paste regex slot `n` (1..=8) into the focused window.
    PasteSlot(u8),
    ToggleNotes,
    ToggleSpeedrun,
    SpeedrunToggle,
    SpeedrunSplit,
    SpeedrunFinish,
    SpeedrunReset,
    /// Send chat macro `n` (1..=9).
    SendMacro(u8),
    /// Diagnostic event: macro chord pressed while PoE2 was not detected as focused.
    MacroSkippedNotFocused(u8),
    ToggleWhiteboard,
    ToggleWheel,
    ToggleKeyboard,
    /// Copy the hovered item and show it.
    CaptureItem,
    /// Copy the hovered item, show it, and run live market/trade price lookup.
    PriceCheck,
    HideItem,
    /// Search the stash for the last captured (or hovered) item name/base.
    StashSearchItem,
    /// Toggle the Class / Ascendancy radial picker.
    ToggleClassPicker,
    /// Capture the configured region and read it with OCR.
    ScanScreen,
    /// Wheel clicks: positive scrolls up, negative down.
    Scroll(i32),
    /// Show or hide the control window without closing it.
    ToggleControlWindow,
    /// One key that hides every overlay and the control window; press again to restore
    /// the in-play overlays.
    PanicHide,
    /// Diagnostic telemetry emitted from the low-level keyboard hook (off-thread logging).
    HookDiag {
        kind: u8,
        vk: u32,
        scan: u32,
        mods: Mods,
        in_game: bool,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Bind {
    pub vk: u32,
    pub mods: Mods,
    pub action: Action,
}

/// Parse `"F2"`, `"Shift+F3"`, `"Ctrl+Alt+Q"` into a virtual-key code and modifiers.
///
/// Returns `None` for anything unrecognised, so a typo in the config disables one
/// hotkey instead of panicking or silently binding to a wrong key.
pub fn parse(spec: &str) -> Option<(u32, Mods)> {
    let mut mods = Mods::default();
    let mut key: Option<&str> = None;
    for part in spec.split('+') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "shift" => mods.shift = true,
            "ctrl" | "control" => mods.ctrl = true,
            "alt" => mods.alt = true,
            _ => {
                if key.is_some() {
                    return None; // two non-modifier keys
                }
                key = Some(part);
            }
        }
    }
    let vk = parse_vk(key?)?;
    Some((vk, mods))
}

fn parse_vk(name: &str) -> Option<u32> {
    let upper = name.to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix('F') {
        if let Ok(n) = rest.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x70 + n - 1);
            }
            return None;
        }
    }
    if upper.len() == 1 {
        let c = upper.as_bytes()[0];
        if c.is_ascii_uppercase() {
            return Some(c as u32);
        }
        if c.is_ascii_digit() {
            return Some(c as u32); // 0x30..0x39 = '0'..'9'
        }
    }
    let named = match upper.as_str() {
        "SPACE" => 0x20,
        "TAB" => 0x09,
        "ENTER" | "RETURN" => 0x0D,
        "ESC" | "ESCAPE" => 0x1B,
        "BACKSPACE" => 0x08,
        "CAPSLOCK" => 0x14,
        "BACKQUOTE" | "GRAVE" => 0xC0,
        "SEMICOLON" => 0xBA,
        "QUOTE" => 0xDE,
        "COMMA" => 0xBC,
        "PERIOD" => 0xBE,
        "SLASH" => 0xBF,
        "MINUS" => 0xBD,
        "EQUALS" => 0xBB,
        "UP" => 0x26,
        "DOWN" => 0x28,
        "LEFT" => 0x25,
        "RIGHT" => 0x27,
        "HOME" => 0x24,
        "END" => 0x23,
        "INSERT" => 0x2D,
        "DELETE" => 0x2E,
        "PAGEUP" => 0x21,
        "PAGEDOWN" => 0x22,
        _ => return None,
    };
    Some(named)
}

/// Whether `action` is a typing chord.
///
/// These chords mean something else in every other window — Shift+digit types a symbol,
/// Ctrl+Shift+F opens a find bar — and some of them copy from the clipboard and inject
/// keystrokes into whatever is focused, so the hook only lets them through in the game.
#[cfg(windows)]
fn is_typing_chord(action: Action) -> bool {
    matches!(
        action,
        Action::PasteSlot(_) | Action::SendMacro(_) | Action::StashSearchItem
    )
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::win32::{DispatchMessageW, GetMessageW, TranslateMessage};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU32, AtomicU64};
    use std::time::{Duration, Instant};

    const WH_KEYBOARD_LL: i32 = 13;
    const WM_KEYDOWN: usize = 0x0100;
    const WM_KEYUP: usize = 0x0101;
    const WM_SYSKEYDOWN: usize = 0x0104;
    const WM_SYSKEYUP: usize = 0x0105;
    const WM_HOTKEY: u32 = 0x0312;
    const WM_APP_SYNC: u32 = 0x8001;
    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_SHIFT: u32 = 0x0004;
    const MOD_NOREPEAT: u32 = 0x4000;
    const LLKHF_INJECTED: u32 = 0x10;
    const VK_SHIFT: i32 = 0x10;
    const VK_CONTROL: i32 = 0x11;
    const VK_MENU: i32 = 0x12;
    const VK_LSHIFT: i32 = 0xA0;
    const VK_RSHIFT: i32 = 0xA1;
    const VK_LCONTROL: i32 = 0xA2;
    const VK_RCONTROL: i32 = 0xA3;
    const VK_LMENU: u32 = 0xA4;
    const VK_RMENU: u32 = 0xA5;
    /// `THREAD_PRIORITY_ABOVE_NORMAL`. The hook callback must answer before
    /// `LowLevelHooksTimeout` (1 s worst case) even while a game is loading a level.
    const THREAD_PRIORITY_ABOVE_NORMAL: i32 = 1;

    #[repr(C)]
    struct KbdLlHookStruct {
        vk_code: u32,
        scan_code: u32,
        flags: u32,
        time: u32,
        extra_info: usize,
    }

    use crate::win32::Msg;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut core::ffi::c_void;
        fn GetLastError() -> u32;
        fn GetCurrentThread() -> isize;
        fn GetCurrentThreadId() -> u32;
        fn SetThreadPriority(thread: isize, priority: i32) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWindowsHookExW(id: i32, proc: Option<unsafe extern "system" fn(i32, usize, isize) -> isize>, module: isize, thread: u32) -> isize;
        fn CallNextHookEx(hook: isize, code: i32, wparam: usize, lparam: isize) -> isize;
        fn UnhookWindowsHookEx(hook: isize) -> i32;
        fn GetAsyncKeyState(key: i32) -> i16;
        fn PeekMessageW(msg: *mut Msg, window: isize, min: u32, max: u32, remove: u32) -> i32;
        fn RegisterHotKey(hwnd: isize, id: i32, modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(hwnd: isize, id: i32) -> i32;
        fn PostThreadMessageW(thread_id: u32, msg: u32, wparam: usize, lparam: isize) -> i32;
    }

    static BINDS: OnceLock<Mutex<Vec<Bind>>> = OnceLock::new();
    static BINDS_VERSION: AtomicU64 = AtomicU64::new(1);
    static SINK: OnceLock<SyncSender<Action>> = OnceLock::new();
    static ALT_WATCH: OnceLock<(Arc<AtomicBool>, Arc<AtomicBool>)> = OnceLock::new();
    static GAME_FOCUSED: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    static CAPTURING: AtomicBool = AtomicBool::new(false);
    static HOOK_TID: AtomicU32 = AtomicU32::new(0);
    static SEEN_WM_HOTKEY: AtomicBool = AtomicBool::new(false);
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    const ZERO_U64: AtomicU64 = AtomicU64::new(0);
    static LAST_VK_FIRE: [AtomicU64; 256] = [ZERO_U64; 256];
    const FALSE_BOOL: AtomicBool = AtomicBool::new(false);
    /// Per-key "currently held" latch. Windows sends a `WM_KEYDOWN` for every
    /// auto-repeat while a key is held, so a held F7 would otherwise start and pause the
    /// timer in the same press. Released on the matching key-up.
    static KEY_HELD: [AtomicBool; 256] = [FALSE_BOOL; 256];
    static SEEN_IDLE: AtomicBool = AtomicBool::new(false);
    static SEEN_IN_GAME: AtomicBool = AtomicBool::new(false);
    static SEEN_FALLBACK: AtomicBool = AtomicBool::new(false);

    fn binds() -> &'static Mutex<Vec<Bind>> {
        BINDS.get_or_init(|| Mutex::new(Vec::new()))
    }

    fn elapsed_ms() -> u64 {
        let start = EPOCH.get_or_init(Instant::now);
        u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Prevent the hook and the GetAsyncKeyState poller from double-firing the same
    /// physical keypress.
    fn claim_vk_fire(vk: u32, now_ms: u64) -> bool {
        let stamp = now_ms.max(1);
        let Some(slot) = LAST_VK_FIRE.get(vk as usize) else {
            return true;
        };
        let prev = slot.load(Ordering::Relaxed);
        if prev != 0 && stamp.saturating_sub(prev) <= 80 {
            return false;
        }
        slot.compare_exchange(prev, stamp, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
    }

    /// Connect the Alt-hold temporary overlay hide flag and its enable switch.
    pub fn set_alt_watch(alt_hidden: Arc<AtomicBool>, enabled: Arc<AtomicBool>) {
        let _ = ALT_WATCH.set((alt_hidden, enabled));
    }

    /// Share the engine's non-blocking `game_focused` flag so the hook never performs
    /// cross-process `GetWindowTextW` queries.
    pub fn set_game_focus_flag(flag: Arc<AtomicBool>) {
        let _ = GAME_FOCUSED.set(flag);
    }

    /// Pause global hotkey firing while the user is pressing a key to bind a hotkey in the UI.
    pub fn set_capturing(capturing: bool) {
        if CAPTURING.swap(capturing, Ordering::Release) != capturing {
            // Logged because "the hotkey does nothing" is otherwise indistinguishable
            // from a stuck capture mode.
            crate::log::line(format!("hotkeys: capture mode {capturing}"));
            notify_hook_thread_sync();
        }
    }

    fn is_in_game() -> bool {
        GAME_FOCUSED
            .get()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    fn held(vk: i32) -> bool {
        // SAFETY: querying key state is always safe.
        unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
    }

    fn current_mods() -> Mods {
        Mods {
            shift: held(VK_SHIFT) || held(VK_LSHIFT) || held(VK_RSHIFT),
            ctrl: held(VK_CONTROL) || held(VK_LCONTROL) || held(VK_RCONTROL),
            alt: held(VK_MENU) || held(VK_LMENU as i32) || held(VK_RMENU as i32),
        }
    }

    fn dispatch_action(action: Action, vk: u32, scan: u32, mods: Mods, in_game: bool) -> bool {
        let Some(tx) = SINK.get() else {
            return false;
        };
        if is_typing_chord(action) && !in_game {
            if let Action::SendMacro(slot) = action {
                let _ = tx.try_send(Action::MacroSkippedNotFocused(slot));
            } else {
                let _ = tx.try_send(Action::HookDiag {
                    kind: 2,
                    vk,
                    scan,
                    mods,
                    in_game: false,
                });
            }
            return false;
        }
        let _ = tx.try_send(action);
        true
    }

    fn notify_hook_thread_sync() {
        let tid = HOOK_TID.load(Ordering::Acquire);
        if tid != 0 {
            // SAFETY: posting to our own live message-pump thread only asks it to
            // re-register the hotkeys.
            unsafe {
                PostThreadMessageW(tid, WM_APP_SYNC, 0, 0);
            }
        }
    }

    /// Typing chords must stay usable in normal desktop windows when PoE2 is not
    /// focused, and F1 keeps its native meaning, so those are hook-only.
    fn register_hotkey_eligible(action: Action) -> bool {
        !is_typing_chord(action) && !matches!(action, Action::ToggleControlWindow)
    }

    fn mods_to_win32(mods: Mods) -> u32 {
        let mut out = MOD_NOREPEAT;
        if mods.alt {
            out |= MOD_ALT;
        }
        if mods.ctrl {
            out |= MOD_CONTROL;
        }
        if mods.shift {
            out |= MOD_SHIFT;
        }
        out
    }

    /// Mirror the bind table into the system's hotkey table.
    ///
    /// This is a fallback for when the low-level hook is not delivered (Windows can drop
    /// it silently). The hook is tried first for every key, and `claim_vk_fire` keeps the
    /// two from dispatching the same press twice.
    unsafe fn sync_registered_hotkeys(registered: &mut Vec<(i32, Bind)>, log_failures: bool) {
        for (id, _) in registered.drain(..) {
            unsafe { UnregisterHotKey(0, id) };
        }
        if CAPTURING.load(Ordering::Acquire) {
            return;
        }
        let snapshot = binds().lock().map(|b| b.clone()).unwrap_or_default();
        let total = snapshot.len();
        let mut failures = Vec::new();
        for bind in snapshot {
            if !register_hotkey_eligible(bind.action) {
                continue;
            }
            let id = i32::try_from(registered.len() + 1).unwrap_or(i32::MAX);
            let ok = unsafe { RegisterHotKey(0, id, mods_to_win32(bind.mods), bind.vk) } != 0;
            if ok {
                registered.push((id, bind));
            } else if failures.len() < 4 {
                failures.push((bind, unsafe { GetLastError() }));
            }
        }
        if log_failures {
            crate::log::line(format!(
                "hotkeys: RegisterHotKey fallback active ({}/{} bindings)",
                registered.len(),
                total
            ));
            for (bind, err) in failures {
                crate::log::line(format!(
                    "hotkeys: RegisterHotKey unavailable for {:?} (vk=0x{:02X}, err={err})",
                    bind.action, bind.vk
                ));
            }
        }
    }

    unsafe extern "system" fn hook_proc(code: i32, wparam: usize, lparam: isize) -> isize {
        if code < 0 {
            return unsafe { CallNextHookEx(0, code, wparam, lparam) };
        }
        let info = unsafe { &*(lparam as *const KbdLlHookStruct) };
        // Track physical Alt press/release for temporary overlay hiding without swallowing Alt.
        if (info.flags & LLKHF_INJECTED == 0)
            && matches!(info.vk_code, x if x == VK_MENU as u32 || x == VK_LMENU || x == VK_RMENU)
        {
            let down = wparam == WM_KEYDOWN || wparam == WM_SYSKEYDOWN;
            let up = wparam == WM_KEYUP || wparam == WM_SYSKEYUP;
            if down || up {
                if let Some((alt_hidden, enabled)) = ALT_WATCH.get() {
                    let next = down && enabled.load(Ordering::Relaxed);
                    alt_hidden.store(next, Ordering::Relaxed);
                }
            }
        }
        // While binding a new hotkey in the UI, let every key reach the app unintercepted.
        if CAPTURING.load(Ordering::Relaxed) {
            return unsafe { CallNextHookEx(0, code, wparam, lparam) };
        }
        // Never react to our own injected keystrokes.
        if info.flags & LLKHF_INJECTED != 0 {
            return unsafe { CallNextHookEx(0, code, wparam, lparam) };
        }
        // Release the auto-repeat latch on the matching key-up.
        if wparam == WM_KEYUP || wparam == WM_SYSKEYUP {
            if let Some(slot) = KEY_HELD.get(info.vk_code as usize) {
                slot.store(false, Ordering::Relaxed);
            }
            return unsafe { CallNextHookEx(0, code, wparam, lparam) };
        }
        // WM_SYSKEYDOWN covers Alt combinations.
        if wparam != WM_KEYDOWN && wparam != WM_SYSKEYDOWN {
            return unsafe { CallNextHookEx(0, code, wparam, lparam) };
        }
        // True for every auto-repeat after the first keydown of a held key.
        let repeat = KEY_HELD
            .get(info.vk_code as usize)
            .is_some_and(|slot| slot.swap(true, Ordering::Relaxed));

        let mods = current_mods();
        let is_modifier_key = matches!(
            info.vk_code as i32,
            VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_CONTROL | VK_LCONTROL | VK_RCONTROL | VK_MENU
        ) || info.vk_code == VK_LMENU
            || info.vk_code == VK_RMENU;

        let in_game = is_in_game();
        if (!SEEN_IDLE.load(Ordering::Relaxed) || !SEEN_IN_GAME.load(Ordering::Relaxed))
            && !is_modifier_key
        {
            let flag = if in_game { &SEEN_IN_GAME } else { &SEEN_IDLE };
            if !flag.swap(true, Ordering::Relaxed) {
                if let Some(tx) = SINK.get() {
                    let _ = tx.try_send(Action::HookDiag {
                        kind: if in_game { 1 } else { 0 },
                        vk: info.vk_code,
                        scan: info.scan_code,
                        mods,
                        in_game,
                    });
                }
            }
        }

        let action = binds()
            .try_lock()
            .ok()
            .and_then(|b| b.iter().find(|x| x.vk == info.vk_code && x.mods == mods).map(|x| x.action));

        if let Some(action) = action {
            if repeat {
                // A held key must not re-trigger the action; keep swallowing it though.
                if matches!(action, Action::ToggleControlWindow | Action::PanicHide) {
                    return unsafe { CallNextHookEx(0, code, wparam, lparam) };
                }
                return 1;
            }
            if is_typing_chord(action) && !in_game {
                let _ = dispatch_action(action, info.vk_code, info.scan_code, mods, in_game);
                return unsafe { CallNextHookEx(0, code, wparam, lparam) };
            }
            if claim_vk_fire(info.vk_code, elapsed_ms())
                && !dispatch_action(action, info.vk_code, info.scan_code, mods, in_game)
            {
                return unsafe { CallNextHookEx(0, code, wparam, lparam) };
            }
            // Control-window keys are not game keys: let the game receive them too, so
            // F1 keeps its normal meaning while it also steps the app out of the way.
            if matches!(action, Action::ToggleControlWindow | Action::PanicHide) {
                return unsafe { CallNextHookEx(0, code, wparam, lparam) };
            }
            return 1; // swallow: the game must not also see the key
        } else if !is_modifier_key
            && ((mods.ctrl && mods.shift) || (0x70..=0x7B).contains(&info.vk_code))
        {
            if let Some(tx) = SINK.get() {
                let _ = tx.try_send(Action::HookDiag {
                    kind: 2,
                    vk: info.vk_code,
                    scan: info.scan_code,
                    mods,
                    in_game,
                });
            }
        }
        unsafe { CallNextHookEx(0, code, wparam, lparam) }
    }

    fn spawn_async_fallback() {
        std::thread::Builder::new()
            .name("hotkeys-poll".into())
            .spawn(move || {
                // A busy game can starve a normal-priority thread for a whole keypress.
                // SAFETY: current thread is valid; the priority class is advisory.
                unsafe {
                    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                }
                let mut prev_down: HashMap<u32, bool> = HashMap::new();
                let mut seen_ver = 0u64;
                let mut snapshot: Vec<Bind> = Vec::new();
                let mut watched_vks: Vec<u32> = Vec::new();
                loop {
                    std::thread::sleep(Duration::from_millis(10));
                    let ver = BINDS_VERSION.load(Ordering::Relaxed);
                    if ver != seen_ver {
                        if let Ok(guard) = binds().lock() {
                            snapshot = guard.clone();
                            seen_ver = ver;
                            watched_vks.clear();
                            for b in &snapshot {
                                if !watched_vks.contains(&b.vk) {
                                    watched_vks.push(b.vk);
                                }
                            }
                            prev_down.retain(|vk, _| watched_vks.contains(vk));
                            for &vk in &watched_vks {
                                prev_down.entry(vk).or_insert_with(|| held(vk as i32));
                            }
                        }
                    }

                    if CAPTURING.load(Ordering::Relaxed) {
                        for &vk in &watched_vks {
                            prev_down.insert(vk, held(vk as i32));
                        }
                        continue;
                    }

                    let mods = current_mods();
                    let in_game = is_in_game();
                    let now_ms = elapsed_ms();

                    for &vk in &watched_vks {
                        let down = held(vk as i32);
                        let was = prev_down.insert(vk, down).unwrap_or(down);
                        if down && !was {
                            if let Some(bind) = snapshot
                                .iter()
                                .find(|x| x.vk == vk && x.mods == mods)
                            {
                                if (!is_typing_chord(bind.action) || in_game)
                                    && claim_vk_fire(vk, now_ms)
                                    && dispatch_action(bind.action, vk, 0, mods, in_game)
                                    && !SEEN_FALLBACK.swap(true, Ordering::Relaxed)
                                {
                                    crate::log::line(format!(
                                        "hotkeys: fallback captured vk=0x{vk:02X} action={:?} in_game={in_game}",
                                        bind.action
                                    ));
                                }
                            }
                        }
                    }
                }
            })
            .expect("spawn hotkey fallback thread");
    }

    /// Install `WH_KEYBOARD_LL` on a dedicated message-pump thread, with a watchdog that
    /// re-installs it and a 10 ms `GetAsyncKeyState` edge-detection fallback.
    pub fn spawn(bindings: Vec<Bind>, tx: SyncSender<Action>) {
        let count = bindings.len();
        if let Ok(mut b) = binds().lock() {
            *b = bindings;
            BINDS_VERSION.fetch_add(1, Ordering::Relaxed);
        }
        let _ = SINK.set(tx);
        let _ = EPOCH.get_or_init(Instant::now);
        spawn_async_fallback();
        std::thread::Builder::new()
            .name("hotkeys".into())
            .spawn(move || {
                // SAFETY: standard low-level hook + thread message pump.
                unsafe {
                    let mut msg: Msg = std::mem::zeroed();
                    // Force creation of this thread's message queue before installing the hook.
                    PeekMessageW(&mut msg, 0, 0, 0, 0);
                    // The system hotkey table mirrors the bind table as a fallback for
                    // when Windows silently stops delivering the hook. Registered before
                    // the hook install; `claim_vk_fire` keeps the two from double-firing.
                    HOOK_TID.store(GetCurrentThreadId(), Ordering::Release);
                    let mut registered: Vec<(i32, Bind)> = Vec::new();
                    sync_registered_hotkeys(&mut registered, true);

                    let hmod = GetModuleHandleW(core::ptr::null()) as isize;
                    let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), hmod, 0);
                    if hook == 0 {
                        let err = GetLastError();
                        crate::log::line(format!(
                            "hotkeys: SetWindowsHookExW failed (err={err}); RegisterHotKey + poller only"
                        ));
                    } else {
                        let elev = crate::platform::is_process_elevated()
                            .map_or("unknown", |b| if b { "yes" } else { "no" });
                        crate::log::line(format!(
                            "hotkeys: WH_KEYBOARD_LL installed ({count} bindings; process elevated={elev})"
                        ));
                    }

                    let mut ret: i32;
                    while {
                        ret = GetMessageW(&mut msg, 0, 0, 0);
                        ret > 0
                    } {
                        if msg.message == WM_APP_SYNC {
                            sync_registered_hotkeys(
                                &mut registered,
                                !CAPTURING.load(Ordering::Acquire),
                            );
                            continue;
                        }
                        if msg.message == WM_HOTKEY {
                            if CAPTURING.load(Ordering::Relaxed) {
                                continue;
                            }
                            let id = i32::try_from(msg.wparam).unwrap_or(0);
                            if let Some((_, bind)) =
                                registered.iter().find(|(reg_id, _)| *reg_id == id)
                            {
                                let in_game = is_in_game();
                                if claim_vk_fire(bind.vk, elapsed_ms())
                                    && dispatch_action(bind.action, bind.vk, 0, bind.mods, in_game)
                                    && !SEEN_WM_HOTKEY.swap(true, Ordering::Relaxed)
                                {
                                    crate::log::line(format!(
                                        "hotkeys: WM_HOTKEY fired vk=0x{:02X} action={:?} in_game={in_game}",
                                        bind.vk, bind.action
                                    ));
                                }
                            }
                            continue;
                        }
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    let err = if ret < 0 { GetLastError() } else { 0 };
                    crate::log::line(format!("hotkeys: message loop exited (ret={ret}, err={err})"));
                    for (id, _) in registered.drain(..) {
                        UnregisterHotKey(0, id);
                    }
                    if hook != 0 {
                        UnhookWindowsHookEx(hook);
                    }
                }
            })
            .expect("spawn hotkey thread");
    }

    /// Replace the active bindings (e.g. after the user edits them).
    pub fn set_bindings(bindings: Vec<Bind>) {
        let len = bindings.len();
        if let Ok(mut b) = binds().lock() {
            *b = bindings;
            BINDS_VERSION.fetch_add(1, Ordering::Relaxed);
        }
        crate::log::line(format!("hotkeys: rebound {len} bindings"));
        notify_hook_thread_sync();
    }
}

#[cfg(windows)]
pub use win::set_alt_watch;

#[cfg(windows)]
pub use win::set_bindings;

#[cfg(windows)]
pub use win::set_capturing;

#[cfg(windows)]
pub use win::set_game_focus_flag;

#[cfg(windows)]
pub use win::spawn;

#[cfg(not(windows))]
pub fn set_alt_watch(_alt_hidden: Arc<AtomicBool>, _enabled: Arc<AtomicBool>) {}

#[cfg(not(windows))]
pub fn set_game_focus_flag(_flag: Arc<AtomicBool>) {}

#[cfg(not(windows))]
pub fn set_capturing(_capturing: bool) {}

#[cfg(not(windows))]
pub fn spawn(_bindings: Vec<Bind>, _tx: Sender<Action>) {}

#[cfg(not(windows))]
pub fn set_bindings(_bindings: Vec<Bind>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_function_keys() {
        assert_eq!(parse("F2"), Some((0x71, Mods::default())));
        assert_eq!(parse("f12"), Some((0x7B, Mods::default())));
        assert_eq!(parse("F25"), None);
        assert_eq!(parse("F0"), None);
    }

    #[test]
    fn parses_modifiers() {
        let (vk, mods) = parse("Shift+F3").unwrap();
        assert_eq!(vk, 0x72);
        assert!(mods.shift && !mods.ctrl && !mods.alt);

        let (_, mods) = parse("Ctrl+Alt+Q").unwrap();
        assert!(mods.ctrl && mods.alt && !mods.shift);

        // "Control" is accepted as a synonym for Ctrl.
        assert!(parse("Control+Q").unwrap().1.ctrl);
    }

    #[test]
    fn rejects_nonsense() {
        assert_eq!(parse("NotAKey"), None);
        assert_eq!(parse(""), None);
        assert_eq!(parse("A+B"), None);
    }

    #[test]
    fn modifier_order_does_not_matter() {
        let a = parse("Shift+Ctrl+F5").unwrap().1;
        let b = parse("Ctrl+Shift+F5").unwrap().1;
        assert_eq!(a, b);
    }

    #[cfg(windows)]
    #[test]
    fn typing_chords_are_the_ones_that_need_the_game_focused() {
        assert!(is_typing_chord(Action::PasteSlot(1)));
        assert!(is_typing_chord(Action::SendMacro(3)));
        // Ctrl+Shift+F is a typing chord: it must not clear the clipboard or fire
        // Ctrl+F/Ctrl+V into another application.
        assert!(is_typing_chord(Action::StashSearchItem));
        // Function keys stay global.
        assert!(!is_typing_chord(Action::CaptureItem));
        assert!(!is_typing_chord(Action::ScanScreen));
        assert!(!is_typing_chord(Action::ToggleControlWindow));
    }
}
