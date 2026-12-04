//! Reading text off pixels, for panels the game will not let you copy.
//!
//! Windows ships an OCR engine (`Windows.Media.Ocr`) with the language packs already
//! installed, so this needs no model download and no network — which is why it is the
//! first candidate in the M3 gate rather than a bundled ONNX model.
//!
//! Everything here is read-only: an image in, text out. It never writes to the game.
//!
//! **One thread talks to WinRT.** An `OcrEngine` belongs to the apartment that created
//! it, and callers used to arrive from four directions (the hotkey path, the engine, the
//! Settings probe and the CLI), each building a fresh engine on its own thread — which
//! crashed the process with an access violation. Every recognition is instead posted to a
//! worker that owns the one engine, so calls are serialized and no apartment is crossed.
//! `available_language` asks that same worker, so there is exactly one engine per process.

use anyhow::{Context, Result, bail};
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

/// WinRT needs an apartment on the calling thread. Multithreaded is enough here and
/// does not constrain the UI thread's message pump.
fn init() -> Result<()> {
    // A thread that already has an apartment returns RPC_E_CHANGED_MODE; that is fine.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok();
    Ok(())
}

/// One recognised line, with where it was found.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    /// Bounding box in image pixels: `(x, y, width, height)`.
    pub rect: (f32, f32, f32, f32),
}

#[derive(Debug, Clone, Default)]
pub struct Reading {
    pub text: String,
    pub lines: Vec<Line>,
}

impl Reading {
    /// Lines whose text contains `needle`, case-insensitively.
    #[allow(dead_code)] // the panel scanners will use this to find their fields
    pub fn matching(&self, needle: &str) -> Vec<&Line> {
        let needle = needle.to_ascii_lowercase();
        self.lines
            .iter()
            .filter(|line| line.text.to_ascii_lowercase().contains(&needle))
            .collect()
    }
}

/// One recognition request for the worker.
struct Job {
    bgra: Vec<u8>,
    width: u32,
    height: u32,
    reply: mpsc::Sender<Result<Reading>>,
}

/// The worker's address book: a queue plus the language its engine was built for.
struct Worker {
    tx: Mutex<mpsc::Sender<Job>>,
    language: Option<String>,
}

/// The single thread that owns the OCR engine, started on first use.
fn worker() -> &'static Worker {
    static WORKER: OnceLock<Worker> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::channel::<Option<String>>();
        std::thread::Builder::new()
            .name("ocr-worker".into())
            .spawn(move || {
                let _ = init();
                let engine = OcrEngine::TryCreateFromUserProfileLanguages();
                let language = engine.as_ref().ok().and_then(|engine| {
                    engine
                        .RecognizerLanguage()
                        .ok()
                        .and_then(|language| language.LanguageTag().ok())
                        .map(|tag| tag.to_string_lossy())
                });
                // Keep the failure, not just the absence: every job answers with the same
                // reason instead of pretending OCR is merely unavailable.
                let engine = engine.map_err(|error| {
                    format!(
                        "no OCR engine available ({error}). Windows needs a language pack with OCR support."
                    )
                });
                let _ = ready_tx.send(language);
                while let Ok(job) = rx.recv() {
                    let out = match &engine {
                        Ok(engine) => recognize_with(engine, &job.bgra, job.width, job.height),
                        Err(message) => Err(anyhow::anyhow!(message.clone())),
                    };
                    let _ = job.reply.send(out);
                }
            })
            .expect("spawn the OCR worker");
        let language = ready_rx.recv().unwrap_or(None);
        Worker { tx: Mutex::new(tx), language }
    })
}

/// Is an OCR engine available on this machine, and in which language?
///
/// A missing language pack is a normal state, not a bug, so this answers rather than
/// failing — the UI needs to say "no OCR language installed" instead of showing nothing.
pub fn available_language() -> Option<String> {
    worker().language.clone()
}

/// OCR one in-memory BGRA image.
///
/// No file is involved on purpose: WinRT's `StorageFile` refuses paths in restricted
/// execution contexts, and the real use (capturing the game) never has a file to begin
/// with.
pub fn recognize_bgra(bgra: &[u8], width: u32, height: u32) -> Result<Reading> {
    if width == 0 || height == 0 {
        bail!("refusing to OCR an empty image");
    }
    let expected = (width as usize) * (height as usize) * 4;
    if bgra.len() < expected {
        bail!("image buffer is {} bytes, expected {expected}", bgra.len());
    }
    // Validation happens here, before the hop: a bad buffer is the caller's bug and does
    // not deserve a worker round trip.
    let (reply, replied) = mpsc::channel();
    let job = Job { bgra: bgra[..expected].to_vec(), width, height, reply };
    let tx = worker()
        .tx
        .lock()
        .map_err(|_| anyhow::anyhow!("the OCR queue is poisoned"))?
        .clone();
    tx.send(job)
        .map_err(|_| anyhow::anyhow!("the OCR worker is not running"))?;
    replied
        .recv()
        .map_err(|_| anyhow::anyhow!("the OCR worker stopped before answering"))?
}

/// Run one recognition on the engine the worker owns.
///
/// Only the worker thread may call this: that is the whole point of [`worker`].
fn recognize_with(engine: &OcrEngine, bgra: &[u8], width: u32, height: u32) -> Result<Reading> {
    // Bytes -> SoftwareBitmap goes through a DataWriter, which is the documented way to
    // hand a buffer to WinRT.
    let writer = DataWriter::new().context("create a buffer")?;
    writer.WriteBytes(bgra).context("fill the buffer")?;
    let buffer = writer.DetachBuffer().context("detach the buffer")?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        width as i32,
        height as i32,
    )
    .context("wrap the pixels")?;

    let result = engine.RecognizeAsync(&bitmap).context("run OCR")?.join()?;
    let text = result.Text().map(|t| t.to_string_lossy()).unwrap_or_default();

    let mut lines = Vec::new();
    if let Ok(recognised) = result.Lines() {
        for line in recognised {
            let Ok(content) = line.Text() else { continue };
            let mut rect = (0.0, 0.0, 0.0, 0.0);
            if let Ok(words) = line.Words() {
                let mut min_x = f32::MAX;
                let mut min_y = f32::MAX;
                let mut max_x = f32::MIN;
                let mut max_y = f32::MIN;
                for word in words {
                    if let Ok(word_rect) = word.BoundingRect() {
                        min_x = min_x.min(word_rect.X);
                        min_y = min_y.min(word_rect.Y);
                        max_x = max_x.max(word_rect.X + word_rect.Width);
                        max_y = max_y.max(word_rect.Y + word_rect.Height);
                    }
                }
                if min_x <= max_x && min_y <= max_y {
                    rect = (min_x, min_y, max_x - min_x, max_y - min_y);
                }
            }
            lines.push(Line { text: content.to_string_lossy(), rect });
        }
    }

    Ok(Reading { text, lines })
}

/// OCR a captured frame.
pub fn recognize_frame(frame: &crate::capture::Frame) -> Result<Reading> {
    recognize_bgra(&frame.bgra, frame.width, frame.height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture;

    #[test]
    fn an_empty_image_is_refused() {
        assert!(recognize_bgra(&[], 0, 0).is_err());
        assert!(recognize_bgra(&[0; 16], 0, 0).is_err());
    }

    #[test]
    fn a_short_buffer_is_refused() {
        let error = recognize_bgra(&[0; 16], 4, 4).unwrap_err();
        assert!(error.to_string().contains("expected"), "{error}");
    }

    #[test]
    fn reading_matching_is_case_insensitive() {
        let reading = Reading {
            text: "Well of Souls".into(),
            lines: vec![
                Line { text: "Well of Souls".into(), rect: (0.0, 0.0, 10.0, 4.0) },
                Line { text: "Adds Fire Damage".into(), rect: (0.0, 6.0, 10.0, 4.0) },
            ],
        };
        assert_eq!(reading.matching("souls").len(), 1);
        assert_eq!(reading.matching("FIRE").len(), 1);
        assert!(reading.matching("nothing").is_empty());
    }

    /// BOOT-3: one engine, one thread, every caller funnelled onto it.
    ///
    /// Four callers used to build four engines on four threads, which is what faulted.
    /// The point here is that concurrent callers are accepted, never deadlock, and all
    /// come back with the same answer.
    #[test]
    fn recognition_is_serialized_onto_one_worker() {
        let image = vec![255u8; 32 * 32 * 4];
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let image = image.clone();
                std::thread::spawn(move || recognize_bgra(&image, 32, 32).map(|r| r.lines.len()))
            })
            .collect();
        let results: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().expect("a caller thread must not panic"))
            .collect();
        let first = &results[0];
        for result in &results {
            match (first, result) {
                (Ok(a), Ok(b)) => assert_eq!(a, b, "the same image must read the same"),
                (Err(_), Err(_)) => {}
                _ => panic!("callers disagreed: {first:?} vs {result:?}"),
            }
        }
    }

    /// The whole pipeline on this machine: capture the screen, then read it.
    ///
    /// This proves capture, bitmap wrapping and the OCR engine all work together. It
    /// says nothing about the game's fonts — that is what `fixtures/` is for — and it
    /// tolerates an empty screen (a locked workstation has nothing to read).
    ///
    /// Opt-in with `EDGAR_SCREEN_TESTS=1`: it reads the live desktop, which is a side
    /// effect on whoever runs the suite, and it needs an interactive session — outside
    /// one the WinRT capture faults instead of returning an error.
    #[test]
    fn reads_text_off_the_actual_screen() {
        if !crate::capture::screen_tests_enabled() {
            eprintln!("EDGAR_SCREEN_TESTS is not 1; skipping the live-screen OCR test");
            return;
        }
        // WinRT is not safe to drive from parallel test threads; this crashed once.
        let _guard = crate::capture::SCREEN.lock().unwrap_or_else(|e| e.into_inner());
        if available_language().is_none() {
            eprintln!("no OCR language installed; skipping");
            return;
        }
        let Some(frame) = capture::capture(Some((0, 0, 800, 300))).ok() else {
            eprintln!("screen capture unavailable; skipping");
            return;
        };
        let reading = recognize_frame(&frame).expect("OCR the captured screen");
        eprintln!(
            "screen OCR: {} lines, first: {:?}",
            reading.lines.len(),
            reading.lines.first().map(|l| l.text.as_str())
        );
        // A desktop with anything on it yields at least one line; an empty one is fine.
        for line in &reading.lines {
            assert!(!line.text.trim().is_empty(), "blank lines should not be reported");
            assert!(line.rect.2 >= 0.0 && line.rect.3 >= 0.0, "boxes are non-negative");
        }
    }
}

/// Locating a panel by its own text instead of by guessed fractions.
///
/// A full-screen read is slow and noisy, but it tells you *where* a panel is. Find a
/// phrase you know is on it, and the rectangle around that line is the region worth
/// reading properly. That cannot silently point at the wrong place: if the anchor is
/// absent, there is no region at all, and that is reported rather than producing
/// garbage.
pub fn crop_around(
    reading: &Reading,
    anchor: &str,
    padding: f32,
    limits: (u32, u32),
) -> Option<(i32, i32, u32, u32)> {
    let line = reading.matching(anchor).into_iter().next()?;
    let (x, y, w, h) = line.rect;
    let left = (x - padding).max(0.0);
    let top = (y - padding).max(0.0);
    let right = (x + w + padding).min(limits.0 as f32);
    let bottom = (y + h + padding).min(limits.1 as f32);
    if right <= left || bottom <= top {
        return None;
    }
    Some((
        left as i32,
        top as i32,
        (right - left) as u32,
        (bottom - top) as u32,
    ))
}

#[cfg(test)]
mod anchor_tests {
    use super::*;

    /// Lines captured from a full-screen read of a live game client. Kept verbatim
    /// because they are the only real sample of the game's UI text that exists here.
    fn real_reading() -> Reading {
        Reading {
            text: String::new(),
            lines: vec![
                Line { text: "MAP OBJECTIVES".into(), rect: (1500.0, 400.0, 120.0, 14.0) },
                Line { text: "Reach the Well of Souls".into(), rect: (1500.0, 520.0, 190.0, 14.0) },
                Line { text: "Travel to The Withered Willow".into(), rect: (1500.0, 560.0, 230.0, 14.0) },
            ],
        }
    }

    #[test]
    fn an_anchor_locates_its_line_and_pads_around_it() {
        let reading = real_reading();
        let rect = crop_around(&reading, "well of souls", 20.0, (1920, 1080)).expect("found");
        assert_eq!(rect, (1480, 500, 230, 54));
    }

    #[test]
    fn anchoring_is_case_insensitive() {
        let reading = real_reading();
        assert!(crop_around(&reading, "WELL OF SOULS", 0.0, (1920, 1080)).is_some());
    }

    #[test]
    fn a_missing_anchor_yields_no_region_rather_than_a_guess() {
        let reading = real_reading();
        assert_eq!(crop_around(&reading, "Ritual Rewards", 20.0, (1920, 1080)), None);
    }

    #[test]
    fn the_region_is_clamped_to_the_image() {
        let reading = Reading {
            text: String::new(),
            lines: vec![Line { text: "edge".into(), rect: (1900.0, 1070.0, 40.0, 20.0) }],
        };
        let rect = crop_around(&reading, "edge", 20.0, (1920, 1080)).expect("found");
        assert_eq!(rect, (1880, 1050, 40, 30));
    }
}
