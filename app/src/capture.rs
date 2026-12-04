//! Screen capture for the OCR path.
//!
//! GDI `BitBlt` on the desktop device context: no elevation, no WinRT file access, no
//! DWM composition APIs. It reads pixels and hands them back as BGRA, which is what
//! `ocr::recognize_bgra` wants.
//!
//! This exists because WinRT's `StorageFile` refuses paths in restricted execution
//! contexts (the same token restriction that blocks the tray icon), so the OCR path must
//! never touch a file to work.

use anyhow::{Context, Result, bail};

// ------------------------------------------------------------------------ win32

type Hdc = *mut core::ffi::c_void;
type Hbitmap = *mut core::ffi::c_void;
type Hgdiobj = *mut core::ffi::c_void;

const SRCCOPY: u32 = 0x00CC_0020;
const DIB_RGB_COLORS: u32 = 0;
const BI_RGB: u32 = 0;

#[repr(C)]
struct BitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetDC(hwnd: isize) -> Hdc;
    fn ReleaseDC(hwnd: isize, hdc: Hdc) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
    fn CreateCompatibleBitmap(hdc: Hdc, width: i32, height: i32) -> Hbitmap;
    fn SelectObject(hdc: Hdc, object: Hgdiobj) -> Hgdiobj;
    fn BitBlt(dst: Hdc, x: i32, y: i32, w: i32, h: i32, src: Hdc, sx: i32, sy: i32, rop: u32) -> i32;
    fn GetDIBits(
        hdc: Hdc,
        bitmap: Hbitmap,
        start: u32,
        lines: u32,
        bits: *mut core::ffi::c_void,
        info: *mut BitmapInfo,
        usage: u32,
    ) -> i32;
    fn DeleteObject(object: Hgdiobj) -> i32;
    fn DeleteDC(hdc: Hdc) -> i32;
}

/// Serialises tests that touch the screen or the OCR engine.
///
/// The test harness runs tests on parallel threads. WinRT and GDI are not safe to drive
/// concurrently from several threads this way — doing so crashed the test binary with an
/// access violation, which is exactly the kind of failure that looks like a logic bug.
#[cfg(test)]
pub(crate) static SCREEN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A rectangle of pixels, rows top-down, BGRA byte order.
#[derive(Debug, Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// The primary display's size in physical pixels.
pub fn primary_display_size() -> (u32, u32) {
    // SM_CXSCREEN / SM_CYSCREEN.
    let width = unsafe { GetSystemMetrics(0) }.max(1) as u32;
    let height = unsafe { GetSystemMetrics(1) }.max(1) as u32;
    (width, height)
}

/// The largest capture this app will allocate, in bytes.
///
/// A display is the legitimate maximum (4K BGRA is ~33 MB); anything past this is a bad
/// rectangle rather than a screenshot, and `width * height * 4` would overflow a `u32`
/// long before the allocation failed.
const MAX_CAPTURE_BYTES: u64 = 512 * 1024 * 1024;

/// Pixel count in bytes, refusing absurd rectangles instead of overflowing.
fn buffer_bytes(width: u32, height: u32) -> Result<usize> {
    if width == 0 || height == 0 {
        bail!("refusing to capture an empty rectangle");
    }
    let bytes = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4);
    if bytes > MAX_CAPTURE_BYTES {
        bail!(
            "refusing to capture {width}x{height} ({:.0} MB); the limit is {} MB",
            bytes as f64 / (1024.0 * 1024.0),
            MAX_CAPTURE_BYTES / (1024 * 1024)
        );
    }
    usize::try_from(bytes).context("capture size does not fit in memory")
}

/// Capture a screen rectangle. `None` captures the whole primary display.
pub fn capture(rect: Option<(i32, i32, u32, u32)>) -> Result<Frame> {
    let (x, y, width, height) = match rect {
        Some((x, y, w, h)) => (x, y, w, h),
        None => {
            let (w, h) = primary_display_size();
            (0, 0, w, h)
        }
    };
    let bytes = buffer_bytes(width, height)?;

    unsafe {
        let screen = GetDC(0);
        if screen.is_null() {
            bail!("GetDC for the screen failed");
        }
        let memory = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, width as i32, height as i32);
        if memory.is_null() || bitmap.is_null() {
            // A machine that keeps failing to allocate a capture surface must not also
            // accumulate the GDI object that did get created.
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            if !memory.is_null() {
                DeleteDC(memory);
            }
            ReleaseDC(0, screen);
            bail!("could not create a capture surface");
        }
        let previous = SelectObject(memory, bitmap);

        let copied = BitBlt(
            memory, 0, 0, width as i32, height as i32, screen, x, y, SRCCOPY,
        ) != 0;

        let mut frame = Frame { width, height, bgra: vec![0u8; bytes] };
        if copied {
            let mut info = BitmapInfo {
                header: BitmapInfoHeader {
                    bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                    bi_width: width as i32,
                    // Negative height asks for top-down rows, which is what the OCR
                    // buffer expects; the default bottom-up order would flip the image.
                    bi_height: -(height as i32),
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    bi_size_image: 0,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                colors: [0],
            };
            let lines = GetDIBits(
                memory,
                bitmap,
                0,
                height,
                frame.bgra.as_mut_ptr() as *mut core::ffi::c_void,
                &mut info,
                DIB_RGB_COLORS,
            );
            if lines == 0 {
                SelectObject(memory, previous);
                DeleteObject(bitmap);
                DeleteDC(memory);
                ReleaseDC(0, screen);
                bail!("GetDIBits returned no rows");
            }
        }

        SelectObject(memory, previous);
        DeleteObject(bitmap);
        DeleteDC(memory);
        ReleaseDC(0, screen);

        if !copied {
            bail!("BitBlt failed to copy the screen");
        }
        Ok(frame)
    }
}

/// Save a frame as a 32-bit BMP, which needs no encoder and is easy to inspect by hand.
pub fn save_bmp(frame: &Frame, path: &std::path::Path) -> Result<()> {
    use std::io::Write;

    let row_bytes = frame.width * 4;
    let image_bytes = row_bytes * frame.height;
    let file_bytes = 14 + 40 + image_bytes;

    let mut file = std::fs::File::create(path)
        .with_context(|| format!("create {}", path.display()))?;
    // BITMAPFILEHEADER
    file.write_all(b"BM")?;
    file.write_all(&(file_bytes as u32).to_le_bytes())?;
    file.write_all(&0u32.to_le_bytes())?;
    file.write_all(&(14u32 + 40).to_le_bytes())?;
    // BITMAPINFOHEADER
    file.write_all(&40u32.to_le_bytes())?;
    file.write_all(&(frame.width as i32).to_le_bytes())?;
    file.write_all(&(frame.height as i32).to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?;
    file.write_all(&32u16.to_le_bytes())?;
    file.write_all(&BI_RGB.to_le_bytes())?;
    file.write_all(&image_bytes.to_le_bytes())?;
    file.write_all(&2835i32.to_le_bytes())?;
    file.write_all(&2835i32.to_le_bytes())?;
    file.write_all(&0u32.to_le_bytes())?;
    file.write_all(&0u32.to_le_bytes())?;

    // BMP stores rows bottom-up, so write them in reverse.
    for row in (0..frame.height).rev() {
        let start = (row * row_bytes) as usize;
        file.write_all(&frame.bgra[start..start + row_bytes as usize])?;
    }
    Ok(())
}

/// Whether the live-desktop tests may run.
///
/// They read real pixels off the reviewer's screen — a side effect that should be
/// deliberate — and outside an interactive session the desktop calls fault rather than
/// return an error. `cargo test` therefore skips them unless `EDGAR_SCREEN_TESTS=1`.
#[cfg(test)]
pub(crate) fn screen_tests_enabled() -> bool {
    std::env::var("EDGAR_SCREEN_TESTS").as_deref() == Ok("1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_primary_display_has_a_sane_size() {
        let (w, h) = primary_display_size();
        assert!(w >= 640 && h >= 480, "unexpected display size {w}x{h}");
    }

    #[test]
    fn capture_returns_a_frame_of_the_right_size() {
        if !screen_tests_enabled() {
            eprintln!("EDGAR_SCREEN_TESTS is not 1; skipping the live capture test");
            return;
        }
        let _guard = SCREEN.lock().unwrap_or_else(|e| e.into_inner());
        // A small corner of the screen: cheap, and proves the whole GDI path.
        let frame = capture(Some((0, 0, 64, 32))).expect("capture a corner");
        assert_eq!(frame.width, 64);
        assert_eq!(frame.height, 32);
        assert_eq!(frame.bgra.len(), 64 * 32 * 4);
    }

    #[test]
    fn an_empty_rectangle_is_refused() {
        assert!(capture(Some((0, 0, 0, 10))).is_err());
    }

    #[test]
    fn an_absurd_rectangle_is_refused_before_it_overflows() {
        // 100000 x 100000 x 4 does not fit in a u32; the guard has to fire first.
        let error = buffer_bytes(100_000, 100_000).unwrap_err().to_string();
        assert!(error.contains("refusing"), "{error}");
        assert!(buffer_bytes(u32::MAX, u32::MAX).is_err());
        assert_eq!(buffer_bytes(1920, 1080).unwrap(), 1920 * 1080 * 4);
    }

    #[test]
    fn a_frame_round_trips_through_bmp() {
        if !screen_tests_enabled() {
            eprintln!("EDGAR_SCREEN_TESTS is not 1; skipping the live capture test");
            return;
        }
        let _guard = SCREEN.lock().unwrap_or_else(|e| e.into_inner());
        let frame = capture(Some((0, 0, 16, 8))).expect("capture");
        let path = std::env::temp_dir().join(format!("edgar-capture-{}.bmp", std::process::id()));
        save_bmp(&frame, &path).expect("write bmp");
        let bytes = std::fs::read(&path).expect("read back");
        assert_eq!(&bytes[..2], b"BM");
        assert_eq!(bytes.len(), 14 + 40 + 16 * 8 * 4);
        let _ = std::fs::remove_file(path);
    }
}
