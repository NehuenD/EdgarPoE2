//! Crash reports for a windowed app.
//!
//! Launched from Explorer there is no console, so a panic in the windowed build unwinds the
//! thread, the event loop dies with it, and the window simply disappears. The log never
//! learns why. This puts the panic somewhere the next start can read: the log, for history,
//! and a small marker file, for "the previous run did not shut down cleanly" — which is also
//! the only way to tell a crash from a normal close.
//!
//! The marker is written with plain `std::fs`: a report about a broken process must not
//! depend on the logger, the config, or anything else that might be what broke.

use std::path::{Path, PathBuf};

use crate::paths;

/// Install the panic hook and report a crash from the previous run, if any.
///
/// Call it once, as early as possible: a panic before this point is still invisible. The
/// previous crash is copied into the log here, but its marker is left in place for
/// `take_last_crash`, which is what the caller can show; `clear_marker` on a clean shutdown
/// is what stops it being reported again on the next start.
pub fn install() {
    // Read the marker before the hook is in place. If formatting a report ever panicked,
    // the new panic would otherwise overwrite the marker it was meant to describe.
    let previous_crash = read_marker(&marker_path());
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Report first, then hand over: `report_panic` writes the marker before it goes
        // near the log, and the hook we replaced is the part most likely to fail. A panic
        // that escapes a hook cannot be caught — std checks its panic count before running
        // the hook again and aborts with "thread panicked while processing panic" — so this
        // ordering, not `catch_unwind`, is what keeps the marker on disk.
        report_panic(info);
        previous_hook(info);
    }));
    if let Some(report) = previous_crash {
        log_quietly(&format!("previous run crashed:\n{report}"));
    }
}

/// The crash marker: `<app dir>\crash.txt`.
///
/// Written when a panic escapes; removed on a clean exit.
pub fn marker_path() -> PathBuf {
    marker_in(&paths::app_dir())
}

fn marker_in(dir: &Path) -> PathBuf {
    dir.join("crash.txt")
}

/// Text of the previous run's crash marker, if it existed (and it is consumed).
///
/// Reading removes the marker, so a crash is reported once. Consuming it even when the
/// caller does nothing with the text means a crash cannot reappear on every start forever;
/// the log already kept a copy.
pub fn take_last_crash() -> Option<String> {
    take_crash_from(&marker_path())
}

fn take_crash_from(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let _ = std::fs::remove_file(path);
    Some(text)
}

/// Call on a normal shutdown: no marker means the next start is clean.
///
/// A marker left behind by a kill or a power cut also counts as "did not shut down
/// cleanly", so the next start reports it. That is the useful signal, not a false alarm:
/// the process did not get to say goodbye.
pub fn clear_marker() {
    clear_at(&marker_path());
}

fn clear_at(path: &Path) {
    // A missing marker is the normal case, so nothing here is worth reporting.
    let _ = std::fs::remove_file(path);
}

/// Write the marker and the log line for one panic.
fn report_panic(info: &std::panic::PanicHookInfo<'_>) {
    let text = format_panic(info);
    // Marker first: plain `std::fs`, every error ignored, no logger in the path, so nothing
    // that might have caused the panic can stop the next start from learning about it.
    write_marker(&marker_path(), &text);
    log_quietly(&text);
}

/// Append to the app log, dropping an unwind instead of letting it escape this call.
///
/// `log::line` prints to stderr before it writes the file, and `eprintln!` panics when
/// stderr cannot be written. At start-up — reporting the previous crash — `catch_unwind`
/// turns that into a lost log line. Inside the panic hook it cannot help: std aborts with
/// "thread panicked while processing panic" before a nested panic ever reaches an unwind,
/// which is why `report_panic` writes the marker first.
fn log_quietly(text: &str) {
    let _ = std::panic::catch_unwind(|| crate::log::line(text));
}

/// The report text, as the user will read it: what panicked, where, and how it got there.
fn format_panic(info: &std::panic::PanicHookInfo<'_>) -> String {
    let message = payload_message(info.payload());
    let location = info
        .location()
        .map(|at| format!("{}:{}:{}", at.file(), at.line(), at.column()))
        .unwrap_or_else(|| "unknown location".to_string());
    // `force_capture` rather than `capture`: nobody sets RUST_BACKTRACE before
    // double-clicking a shortcut, so the environment-gated version would report every real
    // crash as "disabled". The cost is paid once, on a path that is ending anyway.
    let backtrace = std::backtrace::Backtrace::force_capture();
    format!("panic: {message}\n  at: {location}\n  backtrace:\n{backtrace}")
}

/// A payload is usually `&str` (a literal) or `String` (`format!`). Anything else came from
/// `panic_any`, and saying so beats writing an empty report.
fn payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic payload was not a string".to_string())
}

fn write_marker(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        // `app_dir` already exists in the app; a scratch path in a test may not.
        let _ = std::fs::create_dir_all(dir);
    }
    let stamp = unix_now();
    // One write: a half-written marker is worse than none, and this runs while the process
    // is already falling over.
    let _ = std::fs::write(path, format!("{text}\nunix: {stamp}\n"));
}

fn read_marker(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// A directory no other test and no other run shares, so parallel tests cannot consume
    /// each other's marker.
    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "poe2-panic-report-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("a writable scratch directory");
        dir
    }

    #[test]
    fn a_report_round_trips_with_its_timestamp_and_is_consumed_once() {
        let dir = scratch();
        let path = marker_in(&dir);
        write_marker(&path, "panic: boom");
        let text = take_crash_from(&path).expect("the marker that was just written");
        assert!(text.contains("panic: boom"), "{text}");
        let stamp = text
            .lines()
            .find_map(|line| line.strip_prefix("unix: "))
            .expect("a Unix timestamp");
        let seconds: u64 = stamp.trim().parse().expect("whole seconds");
        assert!(
            seconds > 1_600_000_000,
            "a Unix timestamp, not a formatted time: {seconds}"
        );
        assert!(!path.exists(), "taking the report consumes it");
        assert!(take_crash_from(&path).is_none(), "and only once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_marker_is_no_crash() {
        // The private helper, not `take_last_crash`: the public one reads the real app
        // directory and would consume a genuine crash report left by a dev run.
        let dir = scratch();
        assert!(take_crash_from(&marker_in(&dir)).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_twice_is_fine() {
        let dir = scratch();
        let path = marker_in(&dir);
        write_marker(&path, "panic: boom");
        clear_at(&path);
        clear_at(&path);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_marker_lives_beside_the_log() {
        let path = marker_path();
        assert!(path.ends_with("crash.txt"));
        assert_eq!(path.parent(), Some(paths::app_dir().as_path()));
    }

    #[test]
    fn a_panic_payload_is_reported_as_text() {
        let literal: &(dyn std::any::Any + Send) = &"boom";
        assert_eq!(payload_message(literal), "boom");

        let owned = String::from("formatted boom");
        let formatted: &(dyn std::any::Any + Send) = &owned;
        assert_eq!(payload_message(formatted), "formatted boom");

        let other_value = 42u8;
        let other: &(dyn std::any::Any + Send) = &other_value;
        assert_eq!(payload_message(other), "panic payload was not a string");
    }
}
