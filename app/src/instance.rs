//! Single-instance guard.
//!
//! Two copies used to run at once: two overlays, two copies of the global hotkey hook and
//! two writers on `config.json`, so whichever saved last silently discarded the other's
//! settings. A second launch now detects the first copy and raises its window instead of
//! starting.
//!
//! The guard is a named kernel mutex rather than a lock file. The kernel owns the name and
//! releases it when the process dies — including a crash — so a dead copy never leaves a
//! stale lock behind, which is exactly the failure a leftover `.lock` file would produce on
//! the next start.

#![cfg(windows)]

use std::sync::{Mutex, OnceLock};

// ------------------------------------------------------------------------ win32

/// This crate models every handle as an `isize` (see `platform` and `tray`).
type Hwnd = isize;

/// The guard handle, kept for the life of the process.
///
/// Dropping or closing it would release the name, and the next launch would then believe it
/// is alone while this copy is still running. Leaking one handle is the price.
static GUARD: Mutex<Option<isize>> = Mutex::new(None);

/// The answer `acquire` gave the first time this process asked.
static ACQUIRED: OnceLock<bool> = OnceLock::new();

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attributes: *const core::ffi::c_void, owner: i32, name: *const u16) -> isize;
    fn OpenMutexW(access: u32, inherit: i32, name: *const u16) -> isize;
    fn GetLastError() -> u32;
    fn SetLastError(code: u32);
    fn CloseHandle(handle: isize) -> i32;
}

// The `user32` declarations match `platform`'s and `tray`'s: a second declaration of one
// symbol with a *different* signature would be undefined behaviour, so `isize` and `i32`
// here are the same types those modules use, deliberately.
#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowW(class_name: *const u16, window_name: *const u16) -> Hwnd;
    fn IsIconic(hwnd: Hwnd) -> i32;
    fn ShowWindow(hwnd: Hwnd, command: i32) -> i32;
    fn SetForegroundWindow(hwnd: Hwnd) -> i32;
}

/// The exact title of the control window.
///
/// `focus_existing` finds the window by this string alone, so `main.rs` must create the
/// control window with it; that coupling is why the constant lives here instead of the
/// literal being repeated.
pub const WINDOW_TITLE: &str = "Edgar";

/// The mutex name.
///
/// `Local\` scopes it to the logon session, so fast user switching gives each user their
/// own copy instead of one user's overlay blocking another's.
const LOCK_NAME: &str = "Local\\Edgar.single";

/// `ERROR_ALREADY_EXISTS`: `CreateMutexW` found the name already taken.
const ERROR_ALREADY_EXISTS: u32 = 183;

/// `ERROR_ACCESS_DENIED`: the name exists but this process may not open it. A
/// medium-integrity process gets this instead of `ERROR_ALREADY_EXISTS` when an elevated
/// copy owns the mutex, so it means "another copy", not "could not tell".
const ERROR_ACCESS_DENIED: u32 = 5;

/// `SYNCHRONIZE`: not a write right, so mandatory integrity control does not strip it and
/// it can still open a mutex that an elevated copy created.
const SYNCHRONIZE: u32 = 0x0010_0000;

/// `SW_RESTORE`: un-minimise and activate.
const SW_RESTORE: i32 = 9;

/// UTF-16 with the NUL terminator the `W` entry points expect. Same helper as `tray`'s,
/// duplicated because that one is private to its module.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

// ------------------------------------------------------------------------ guard

/// Claim the single-instance lock. True for the first copy, false if one is running.
///
/// Call it once, early. The answer is remembered, so a second call in the same process
/// repeats the first: a Windows mutex belongs to the process, and asking the kernel again
/// would report the name as already taken — by us.
pub fn acquire() -> bool {
    *ACQUIRED.get_or_init(claim)
}

fn claim() -> bool {
    claim_named(LOCK_NAME)
}

fn claim_named(lock: &str) -> bool {
    let name = wide(lock);
    // SAFETY: the name is NUL-terminated and outlives the call; null security attributes
    // are the process default, and no class name is involved.
    let handle = unsafe {
        // `GetLastError` is sticky per thread: clear it so an unrelated earlier failure
        // cannot read as "another copy exists".
        SetLastError(0);
        // The mutex is never acquired (`owner` = 0): only the name is being claimed, and a
        // name the kernel cannot hand out twice is the whole guard.
        CreateMutexW(std::ptr::null(), 0, name.as_ptr())
    };
    if handle == 0 {
        // A null handle is not proof that no copy is running. `CreateMutexW` asks for the
        // mutex's full access, and mandatory integrity control denies that write-type
        // request when an elevated copy owns the name, so the call fails with
        // `ERROR_ACCESS_DENIED` instead of returning a handle plus `ERROR_ALREADY_EXISTS`.
        // Probe with the one right that crosses an integrity boundary.
        // SAFETY: the name is NUL-terminated and outlives the call; the sticky last error
        // is cleared first so an unrelated earlier failure cannot decide the answer.
        let existing = unsafe {
            SetLastError(0);
            OpenMutexW(SYNCHRONIZE, 0, name.as_ptr())
        };
        if existing != 0 {
            // Another copy owns the name. Close the probe handle; the mutex lives as long
            // as that copy does.
            // SAFETY: the handle came from `OpenMutexW` and has not been closed.
            unsafe { CloseHandle(existing) };
            return false;
        }
        // SAFETY: reading this thread's last error, from the call that produced `existing`.
        let error = unsafe { GetLastError() };
        // A name we can see but not open is still another copy. Any other failure is a
        // machine where the guard cannot work, and starting is safer than refusing to run.
        return error != ERROR_ACCESS_DENIED;
    }
    // SAFETY: reading this thread's last error, from the call that produced `handle`.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // Another copy owns the name. Close our extra reference so the name lives only as
        // long as that copy does; the handle kept below belongs to the owner instead.
        // SAFETY: the handle came from CreateMutexW and has not been closed.
        unsafe { CloseHandle(handle) };
        return false;
    }
    *GUARD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(handle);
    true
}

// ------------------------------------------------------------------------ focus

/// Bring the already-running copy's control window to the front.
///
/// The window belongs to the other process, which is the normal case: `FindWindowW`,
/// `IsIconic`, `ShowWindow` and `SetForegroundWindow` all work on another process's window,
/// so nothing here needs to own it. False means there was no window with `WINDOW_TITLE` to
/// raise, or the window manager refused to raise it — not that no copy is running, which is
/// `acquire`'s answer.
pub fn focus_existing() -> bool {
    raise_window(WINDOW_TITLE)
}

/// Find one window by exact title, restore it if minimised, then bring it to the front.
fn raise_window(title: &str) -> bool {
    let title = wide(title);
    // SAFETY: the title is NUL-terminated and outlives the call. A null class name is the
    // documented "match any class" search, which is what a lookup by title alone means.
    let hwnd = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
    if hwnd == 0 {
        return false;
    }
    // SAFETY: `hwnd` came from user32. If it closes between these calls they simply fail;
    // a stale handle cannot corrupt memory here.
    unsafe {
        if IsIconic(hwnd) != 0 {
            // `ShowWindow` reports whether the window was previously *visible*, not whether
            // the restore worked. An iconic window is visible by definition, so zero here
            // means the restore was refused.
            if ShowWindow(hwnd, SW_RESTORE) == 0 {
                return false;
            }
        }
        // Windows may refuse a foreground switch between processes and only flash the
        // taskbar. The call's own answer is the honest thing to return either way.
        SetForegroundWindow(hwnd) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_name_is_stable_and_session_local() {
        // Not derived from runtime state: a second copy computes the same string, and the
        // `Local\` prefix keeps two logged-on users from blocking each other.
        assert!(!LOCK_NAME.is_empty());
        assert_eq!(LOCK_NAME, "Local\\Edgar.single");
        assert!(LOCK_NAME.starts_with("Local\\"));
        assert!(LOCK_NAME.contains("Edgar"));
    }

    #[test]
    fn a_title_no_window_can_have_is_not_raised() {
        // `raise_window` takes the title so this test never has to be right about the real
        // one: calling `focus_existing` here would steal focus from whatever is in front.
        assert!(!raise_window("Edgar no such window 7d41f9"));
    }

    #[test]
    fn acquire_is_answered_once_per_process() {
        // A named Windows mutex counts handles, not callers, so a second `CreateMutexW` in
        // this very process would report `ERROR_ALREADY_EXISTS` too. The kernel therefore
        // cannot tell "I am already running" from "another copy is running"; `acquire`
        // remembers its first answer instead, and repeated calls must agree. The value
        // itself depends on whether the app is running on this machine, so only the
        // agreement is asserted here.
        let first = acquire();
        let second = acquire();
        assert_eq!(first, second, "the second call must reuse the first answer");
    }

    #[test]
    fn a_second_claim_of_the_same_name_is_refused() {
        // Unique per process, so a running app cannot influence it, and the second claim
        // exercises the real `ERROR_ALREADY_EXISTS` path.
        let name = format!("Local\\Edgar.test.{}", std::process::id());
        assert!(claim_named(&name), "the first claim must succeed");
        assert!(!claim_named(&name), "the second claim must be refused");
    }
}
