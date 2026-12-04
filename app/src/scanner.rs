//! Where a scan reads, and how a discovered region is remembered.
//!
//! The OCR itself lives in `ocr.rs` and the pixels in `capture.rs`; this module owns the
//! policy that would otherwise be re-decided at every call site:
//!
//! 1. a rectangle the user configured (`scan_rect` in `config.json`) always wins;
//! 2. otherwise the game's client area, because that is where the panel is;
//! 3. otherwise the whole primary display, which is slow and picks up unrelated text, so
//!    the UI says so rather than pretending it is the normal case.
//!
//! It also turns what a read recognised back into a rectangle: the tight box around the
//! matched lines is the region worth saving, which is how a panel gets calibrated from
//! evidence instead of from guessed fractions.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;

/// `(x, y, width, height)` in desktop pixels.
pub type Rect = (i32, i32, u32, u32);

/// The result of one read, ready for a page or the overlay to display.
pub struct ScanOutcome {
    /// One line the user can read without decoding a result code.
    pub status: String,
    pub lines: Vec<crate::ocr::Line>,
    pub text: String,
    pub source: RegionSource,
    /// The region that was captured; `None` means the whole display.
    pub rect: Option<Rect>,
    /// Pixel size of the capture the line boxes are relative to.
    pub size: (u32, u32),
    #[allow(dead_code)] // kept with the capture result for the status line
    pub elapsed_ms: u128,
}

impl ScanOutcome {
    /// The tight box around what was recognised, in *desktop* coordinates.
    ///
    /// Line boxes come back relative to the captured image, so a region read has to be
    /// offset by where the capture started before it can become a saved rectangle.
    pub fn content_rect(&self, padding: f32) -> Option<Rect> {
        let local = union_rect(&self.lines, padding, self.size)?;
        let (dx, dy) = self.rect.map_or((0, 0), |(x, y, _, _)| (x, y));
        Some((local.0 + dx, local.1 + dy, local.2, local.3))
    }
}

/// Capture and read once, with the region policy applied. Runs on a worker thread.
pub fn run(configured: Option<Rect>) -> ScanOutcome {
    let started = std::time::Instant::now();
    let captured = match capture_scan(configured) {
        Ok(captured) => captured,
        Err(error) => {
            return ScanOutcome {
                status: format!("Capture failed: {error:#}"),
                lines: Vec::new(),
                text: String::new(),
                source: RegionSource::Display,
                rect: None,
                size: (0, 0),
                elapsed_ms: started.elapsed().as_millis(),
            };
        }
    };
    let Captured { frame, source, rect } = captured;
    let size = (frame.width, frame.height);
    let elapsed = |start: &std::time::Instant| start.elapsed().as_millis();

    match crate::ocr::recognize_frame(&frame) {
        Ok(reading) => {
            let count = reading.lines.len();
            ScanOutcome {
                status: if count == 0 {
                    format!("Read {}x{} from the {} — no text found", size.0, size.1, source.label())
                } else {
                    format!("Read {}x{} from the {} — {count} lines", size.0, size.1, source.label())
                },
                lines: reading.lines,
                text: reading.text,
                source,
                rect,
                size,
                elapsed_ms: elapsed(&started),
            }
        }
        Err(error) => ScanOutcome {
            status: format!("OCR failed: {error:#}"),
            lines: Vec::new(),
            text: String::new(),
            source,
            rect,
            size,
            elapsed_ms: elapsed(&started),
        },
    }
}

/// A one-shot background job with a result slot.
///
/// A read costs ~90 ms for a panel rectangle and ~700 ms for a display, so doing it inside
/// a click handler freezes the window for that long — long enough to look like the button
/// did nothing. The work runs on its own thread and the view polls for the result.
pub struct Job<T> {
    busy: AtomicBool,
    slot: Mutex<Option<T>>,
}

impl<T> Default for Job<T> {
    fn default() -> Self {
        Self { busy: AtomicBool::new(false), slot: Mutex::new(None) }
    }
}

/// Clears the in-flight flag however the worker leaves its closure, a panic included.
///
/// `busy` is the only thing between a failed read and every later read on the same page: a
/// worker that unwinds without clearing it leaves the page refusing to scan for the rest of
/// the session, because nothing else ever resets the flag.
struct BusyGuard<'a>(&'a AtomicBool);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl<T: Send + 'static> Job<T> {
    /// Whether a job is in flight right now.
    pub fn busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    /// Start `work` unless one is already running. `false` means nothing was started.
    pub fn start<F>(self: &Arc<Self>, work: F) -> bool
    where
        F: FnOnce() -> T + Send + 'static,
    {
        if self.busy.swap(true, Ordering::SeqCst) {
            return false;
        }
        let job = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("scan-read".into())
            .spawn(move || {
                let busy = BusyGuard(&job.busy);
                let value = work();
                let mut slot = job.slot.lock().unwrap_or_else(|e| e.into_inner());
                *slot = Some(value);
                // Say "not busy" while the slot is still locked, so a view that takes the
                // result never also sees the finished job as busy.
                drop(busy);
            });
        if spawned.is_err() {
            // Never leave the slot stuck "busy" if the thread cannot start.
            self.busy.store(false, Ordering::SeqCst);
            return false;
        }
        true
    }

    /// Take the finished result, if there is one.
    pub fn take(&self) -> Option<T> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// Why a capture covered the region it covered. Shown in the status line, because "it
/// read the whole screen" and "it read the panel" look identical in the results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionSource {
    /// `scan_rect` from config.json.
    Configured,
    /// The game's client area, located from its window.
    GameWindow,
    /// Nothing else applied: the whole primary display.
    Display,
}

impl RegionSource {
    /// Short label for the status line.
    pub fn label(self) -> &'static str {
        match self {
            RegionSource::Configured => "configured region",
            RegionSource::GameWindow => "game window",
            RegionSource::Display => "whole display",
        }
    }

    /// True when the region was chosen rather than defaulted.
    #[allow(dead_code)] // asserted by the scanner tests
    pub fn is_explicit(self) -> bool {
        !matches!(self, RegionSource::Display)
    }
}

/// A capture plus the policy decision behind it.
pub struct Captured {
    pub frame: crate::capture::Frame,
    pub source: RegionSource,
    /// `None` means the whole display was read.
    pub rect: Option<Rect>,
}

/// Pick the region to read.
///
/// Separated from the capture so the precedence is testable without a screen.
pub fn resolve_region(configured: Option<Rect>, game: Option<Rect>) -> (Option<Rect>, RegionSource) {
    match (configured, game) {
        (Some(rect), _) => (Some(rect), RegionSource::Configured),
        (None, Some(rect)) => (Some(rect), RegionSource::GameWindow),
        (None, None) => (None, RegionSource::Display),
    }
}

/// The game's client rectangle, when the game is running.
pub fn game_rect() -> Option<Rect> {
    crate::platform::game_window().and_then(|(_, x, y, w, h)| {
        // A minimised or shimmed window can report a non-positive client box; that is not
        // a region worth reading.
        let width = u32::try_from(w).ok()?;
        let height = u32::try_from(h).ok()?;
        (width > 0 && height > 0).then_some((x, y, width, height))
    })
}

/// Capture using the resolution order above.
pub fn capture_scan(configured: Option<Rect>) -> Result<Captured> {
    let (rect, source) = resolve_region(configured, game_rect());
    let frame = crate::capture::capture(rect)?;
    Ok(Captured { frame, source, rect })
}

/// The tight box around a set of recognised lines, padded and clamped to the capture.
///
/// This is the calibration step: scanning wide tells you where the text actually is, and
/// the union of those line boxes is the region to read next time.
pub fn union_rect(lines: &[crate::ocr::Line], padding: f32, limits: (u32, u32)) -> Option<Rect> {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    let mut any = false;

    for line in lines {
        let (x, y, width, height) = line.rect;
        if width <= 0.0 || height <= 0.0 {
            continue;
        }
        any = true;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + width);
        max_y = max_y.max(y + height);
    }
    if !any {
        return None;
    }

    let pad = padding.max(0.0);
    let left = (min_x - pad).max(0.0);
    let top = (min_y - pad).max(0.0);
    let right = (max_x + pad).min(limits.0 as f32);
    let bottom = (max_y + pad).min(limits.1 as f32);
    if right <= left || bottom <= top {
        return None;
    }
    Some((
        left.round() as i32,
        top.round() as i32,
        (right - left).round() as u32,
        (bottom - top).round() as u32,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::Line;

    fn line(text: &str, rect: (f32, f32, f32, f32)) -> Line {
        Line { text: text.to_string(), rect }
    }

    #[test]
    fn a_configured_region_beats_the_game_window() {
        let configured = Some((10, 20, 300, 200));
        let game = Some((0, 0, 1920, 1080));
        assert_eq!(
            resolve_region(configured, game),
            (configured, RegionSource::Configured)
        );
    }

    #[test]
    fn the_game_window_is_the_default_when_nothing_is_configured() {
        let game = Some((100, 50, 1280, 720));
        assert_eq!(
            resolve_region(None, game),
            (game, RegionSource::GameWindow)
        );
    }

    #[test]
    fn the_whole_display_is_the_last_resort_and_says_so() {
        let (rect, source) = resolve_region(None, None);
        assert_eq!(rect, None);
        assert_eq!(source, RegionSource::Display);
        assert!(!source.is_explicit());
    }

    #[test]
    fn a_union_is_padded_and_clamped() {
        let lines = vec![
            line("a", (100.0, 200.0, 40.0, 12.0)),
            line("b", (300.0, 260.0, 50.0, 12.0)),
        ];
        // Bounding box is 100,200 -> 350,272; pad 10 -> 90,190 -> 360,282.
        assert_eq!(union_rect(&lines, 10.0, (1920, 1080)), Some((90, 190, 270, 92)));
    }

    #[test]
    fn a_union_never_leaves_the_capture() {
        let lines = vec![line("edge", (1900.0, 1060.0, 60.0, 20.0))];
        let rect = union_rect(&lines, 40.0, (1920, 1080)).expect("clamped to the image");
        assert!(rect.0 >= 0 && rect.1 >= 0);
        assert!(rect.0 + rect.2 as i32 <= 1920);
        assert!(rect.1 + rect.3 as i32 <= 1080);
    }

    #[test]
    fn empty_lines_produce_no_region_rather_than_a_zero_box() {
        assert_eq!(union_rect(&[], 8.0, (1920, 1080)), None);
        let zero = vec![line("empty", (10.0, 10.0, 0.0, 0.0))];
        assert_eq!(union_rect(&zero, 8.0, (1920, 1080)), None);
    }

    #[test]
    fn a_content_rect_is_offset_by_where_the_capture_started() {
        let outcome = ScanOutcome {
            status: String::new(),
            // Boxes are relative to the captured image, not the desktop.
            lines: vec![line("a", (10.0, 20.0, 30.0, 10.0))],
            text: String::new(),
            source: RegionSource::Configured,
            rect: Some((100, 50, 800, 600)),
            size: (800, 600),
            elapsed_ms: 0,
        };
        assert_eq!(outcome.content_rect(0.0), Some((110, 70, 30, 10)));
        // A whole-display read starts at the origin, so nothing is added.
        let whole = ScanOutcome { rect: None, ..outcome };
        assert_eq!(whole.content_rect(0.0), Some((10, 20, 30, 10)));
    }

    #[test]
    fn a_job_runs_and_reports_its_result_once() {
        let job: Arc<Job<u32>> = Arc::new(Job::default());
        assert!(job.start(|| 7));
        for _ in 0..200 {
            if let Some(value) = job.take() {
                assert_eq!(value, 7);
                assert!(!job.busy(), "finished jobs are not busy");
                assert_eq!(job.take(), None, "a result is handed out once");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("job never finished");
    }

    /// A read that panics must not take the page down with it: the flag has to be cleared
    /// by the unwind, not by a normal return that never happens.
    #[test]
    fn a_panicking_job_does_not_stay_busy() {
        let job: Arc<Job<u32>> = Arc::new(Job::default());
        assert!(job.start(|| panic!("the read failed")));

        for _ in 0..200 {
            if !job.busy() {
                assert_eq!(job.take(), None, "a panicked job publishes nothing");
                assert!(job.start(|| 7), "the page can scan again");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("a panicked job never cleared its busy flag");
    }

    #[test]
    fn a_second_job_is_refused_while_one_runs() {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let job: Arc<Job<()>> = Arc::new(Job::default());
        assert!(job.start(move || {
            let _ = wait.recv();
        }));
        assert!(!job.start(|| ()), "a busy job must refuse to start");
        assert!(job.busy());
        release.send(()).expect("release the worker");
        for _ in 0..200 {
            if job.take().is_some() {
                assert!(!job.busy());
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("job never finished");
    }
}
