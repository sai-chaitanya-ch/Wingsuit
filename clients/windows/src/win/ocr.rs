//! Native Windows on-device OCR via WinRT `Windows.Media.Ocr`.
//!
//! 100% local: never uploads images or text. Frame captures always flow through
//! `privacy::plan_capture()` + `WinCapture::grab()` so password-field blackout,
//! Private App isolation, and `WDA_EXCLUDEFROMCAPTURE` overlay exclusion hold.

use std::time::{Duration, Instant};

use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::HSTRING;
use wingsuit_client_core::backend::Capture;

use super::{capture, jpeg};
use crate::frame::Bgra;
use crate::ocr::{OcrLanguageInfo, OcrReport, OcrWordItem, select_ocr_language, validate_bgra_input};

const OCR_TIMEOUT: Duration = Duration::from_secs(10);

fn init_mta() {
    // SAFETY: harmless on a thread that already initialized COM/WinRT MTA.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

/// Enumerate all OCR recognizer languages installed on this Windows host.
pub fn list_ocr_languages() -> Result<Vec<OcrLanguageInfo>, String> {
    init_mta();
    let langs = OcrEngine::AvailableRecognizerLanguages().map_err(|e| format!("Windows.Media.Ocr unavailable: {e}"))?;
    let count = langs
        .Size()
        .map_err(|e| format!("AvailableRecognizerLanguages::Size failed: {e}"))?;
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        let Ok(lang) = langs.GetAt(i) else { continue };
        let tag = lang.LanguageTag().map(|s| s.to_string()).unwrap_or_default();
        let display_name = lang.DisplayName().map(|s| s.to_string()).unwrap_or_default();
        if !tag.is_empty() {
            out.push(OcrLanguageInfo { tag, display_name });
        }
    }
    Ok(out)
}

fn create_engine(requested_lang: &str) -> Result<(OcrEngine, String, Option<String>), String> {
    let available = list_ocr_languages()?;
    let (selected, warning) = select_ocr_language(&available, requested_lang)?;
    if let Some(info) = selected {
        let lang = Language::CreateLanguage(&HSTRING::from(info.tag.as_str()))
            .map_err(|e| format!("Language::CreateLanguage({}) failed: {e}", info.tag))?;
        let engine = OcrEngine::TryCreateFromLanguage(&lang)
            .map_err(|e| format!("OcrEngine::TryCreateFromLanguage({}) failed: {e}", info.tag))?;
        let used = engine
            .RecognizerLanguage()
            .and_then(|l| l.LanguageTag())
            .map(|s| s.to_string())
            .unwrap_or(info.tag);
        Ok((engine, used, warning))
    } else {
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()
            .or_else(|_| {
                let fallback = &available[0];
                let lang = Language::CreateLanguage(&HSTRING::from(fallback.tag.as_str()))?;
                OcrEngine::TryCreateFromLanguage(&lang)
            })
            .map_err(|e| format!("OcrEngine creation failed: {e}"))?;
        let used = engine
            .RecognizerLanguage()
            .and_then(|l| l.LanguageTag())
            .map(|s| s.to_string())
            .unwrap_or_else(|_| available[0].tag.clone());
        Ok((engine, used, warning))
    }
}

/// Run local Windows.Media.Ocr over an already-redacted `Bgra` bitmap.
pub fn recognize_bgra(img: &Bgra, preferred_lang: &str, is_cancelled: &dyn Fn() -> bool) -> Result<OcrReport, String> {
    validate_bgra_input(img.width, img.height, img.data.len())?;
    if is_cancelled() {
        return Err("OCR canceled.".into());
    }
    init_mta();
    let (engine, used_lang, warning) = create_engine(preferred_lang)?;

    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(8192);
    if img.width > max_dim || img.height > max_dim {
        return Err(format!(
            "OCR image ({}x{}) exceeds Windows.Media.Ocr limit ({max_dim}px).",
            img.width, img.height
        ));
    }

    let w_i32 = i32::try_from(img.width).map_err(|_| "OCR width overflow")?;
    let h_i32 = i32::try_from(img.height).map_err(|_| "OCR height overflow")?;

    let writer = DataWriter::new().map_err(|e| format!("OCR DataWriter failed: {e}"))?;
    writer
        .WriteBytes(&img.data)
        .map_err(|e| format!("OCR WriteBytes failed: {e}"))?;
    let buffer = writer
        .DetachBuffer()
        .map_err(|e| format!("OCR DetachBuffer failed: {e}"))?;

    let bitmap = SoftwareBitmap::Create(BitmapPixelFormat::Bgra8, w_i32, h_i32)
        .map_err(|e| format!("SoftwareBitmap::Create failed: {e}"))?;
    bitmap
        .CopyFromBuffer(&buffer)
        .map_err(|e| format!("SoftwareBitmap::CopyFromBuffer failed: {e}"))?;

    let op = engine
        .RecognizeAsync(&bitmap)
        .map_err(|e| format!("OcrEngine::RecognizeAsync failed: {e}"))?;

    let started = Instant::now();
    loop {
        if is_cancelled() {
            let _ = op.Cancel();
            return Err("OCR canceled.".into());
        }
        if started.elapsed() > OCR_TIMEOUT {
            let _ = op.Cancel();
            return Err("Local OCR timed out.".into());
        }
        // AsyncStatus values: 0 = Started, 1 = Completed, 2 = Canceled, 3 = Error.
        match op.Status().map(|s| s.0) {
            Ok(1) => break,
            Ok(2) => return Err("OCR canceled.".into()),
            Ok(3) => {
                let code = op.ErrorCode().map(|h| h.to_string()).unwrap_or_default();
                return Err(format!("Local OCR failed ({code})."));
            }
            Ok(_) => std::thread::sleep(Duration::from_millis(8)),
            Err(e) => return Err(format!("Local OCR status error: {e}")),
        }
    }

    let result = op
        .GetResults()
        .map_err(|e| format!("OcrEngine::GetResults failed: {e}"))?;
    let full_text = result.Text().map(|s| s.to_string()).unwrap_or_default();
    let mut words = Vec::new();
    if let Ok(lines) = result.Lines() {
        let lcount = lines.Size().unwrap_or(0);
        for li in 0..lcount {
            let Ok(line) = lines.GetAt(li) else { continue };
            let Ok(lw) = line.Words() else { continue };
            let wcount = lw.Size().unwrap_or(0);
            for wi in 0..wcount {
                let Ok(word) = lw.GetAt(wi) else { continue };
                let text = word.Text().map(|s| s.to_string()).unwrap_or_default();
                let Ok(rect) = word.BoundingRect() else { continue };
                if !text.is_empty() {
                    words.push(OcrWordItem {
                        text,
                        x: f64::from(rect.X),
                        y: f64::from(rect.Y),
                        w: f64::from(rect.Width),
                        h: f64::from(rect.Height),
                    });
                }
            }
        }
    }

    Ok(OcrReport {
        language: used_lang,
        words,
        text: full_text,
        warning,
    })
}

/// Decode an already-redacted JPEG frame via WIC and run local Windows.Media.Ocr.
pub fn recognize_jpeg(
    jpeg_bytes: &[u8],
    preferred_lang: &str,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<OcrReport, String> {
    if is_cancelled() {
        return Err("OCR canceled.".into());
    }
    init_mta();
    let decoder = jpeg::Jpeg::new()?;
    let decoded = decoder.decode(jpeg_bytes)?;
    recognize_bgra(&decoded, preferred_lang, is_cancelled)
}

/// Capture the active monitor (or bound Private App) via `WinCapture` and run local OCR.
/// Password fields are already masked inside `WinCapture::grab()`, Private App isolation
/// is enforced by `privacy::plan_capture()`, and Wingsuit's overlay is excluded by DWM.
pub fn ocr_current_frame(
    target_app: Option<&str>,
    preferred_lang: &str,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<OcrReport, String> {
    if is_cancelled() {
        return Err("OCR canceled.".into());
    }
    let binding = target_app
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(super::find_target)
        .transpose()?;
    let mut cap = capture::WinCapture::new(binding)?;
    let displays = cap.displays();
    let windows = cap.windows();
    let (scope, display) = if let Some(b) = binding {
        let d = wingsuit_client_core::privacy::private_display(b, &displays, &windows).unwrap_or(1);
        (
            wingsuit_client_core::privacy::CaptureScope::Private {
                display: d,
                binding: b,
                name: target_app.unwrap_or_default().to_string(),
            },
            d,
        )
    } else {
        (
            wingsuit_client_core::privacy::CaptureScope::FullScreen { display: 1 },
            1,
        )
    };
    let di = displays
        .iter()
        .find(|d| d.id == display)
        .or_else(|| displays.first())
        .ok_or("No monitor found for local OCR.")?;
    let bounds = [di.origin[0], di.origin[1], di.width_pt, di.height_pt];
    let plan = wingsuit_client_core::privacy::plan_capture(&scope, bounds, &windows)
        .map_err(|r| format!("Local OCR refused: {r:?}"))?;
    let frame = cap.grab(display, &plan)?;
    let decoder = jpeg::Jpeg::new()?;
    let decoded = decoder.decode(&frame.jpeg)?;
    recognize_bgra(&decoded, preferred_lang, is_cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::find_text_matches;

    /// Render black text on a crisp white BGRA bitmap via Win32 GDI for real OCR testing.
    fn render_test_bitmap(text: &str, width: u32, height: u32) -> Bgra {
        use windows::Win32::Foundation::{COLORREF, RECT};
        use windows::Win32::Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush,
            DIB_RGB_COLORS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FONT_CHARSET,
            FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY, FW_BOLD, FillRect, GdiFlush, HGDIOBJ,
            SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
        };

        unsafe {
            let dc = CreateCompatibleDC(None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32), // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let dib = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).expect("dib");
            let old_bm = SelectObject(dc, HGDIOBJ(dib.0));

            let bg = CreateSolidBrush(COLORREF(0x00FF_FFFF));
            let rect = RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            let _ = FillRect(dc, &rect, bg);
            let _ = DeleteObject(HGDIOBJ(bg.0));

            let font = CreateFontW(
                -42,
                0,
                0,
                0,
                FW_BOLD.0 as i32,
                0,
                0,
                0,
                FONT_CHARSET(0),
                FONT_OUTPUT_PRECISION(0),
                FONT_CLIP_PRECISION(0),
                FONT_QUALITY(0),
                0,
                windows::core::w!("Segoe UI"),
            );
            let old_font = SelectObject(dc, HGDIOBJ(font.0));
            let _ = SetBkMode(dc, TRANSPARENT);
            let _ = SetTextColor(dc, COLORREF(0x0000_0000));
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            let mut trect = RECT {
                left: 24,
                top: 0,
                right: width as i32 - 24,
                bottom: height as i32,
            };
            let _ = DrawTextW(dc, &mut wide, &mut trect, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            let _ = GdiFlush();

            let len = (width as usize) * (height as usize) * 4;
            let data = std::slice::from_raw_parts(bits as *const u8, len).to_vec();

            let _ = SelectObject(dc, old_font);
            let _ = SelectObject(dc, old_bm);
            let _ = DeleteObject(HGDIOBJ(font.0));
            let _ = DeleteObject(HGDIOBJ(dib.0));
            let _ = DeleteDC(dc);

            Bgra { width, height, data }
        }
    }

    #[test]
    fn list_languages_and_real_english_ocr_recognize_gdi_text() {
        let _ = super::super::init();
        let langs = list_ocr_languages().expect("list_ocr_languages");
        if langs.is_empty() {
            return;
        }
        let img = render_test_bitmap("Wingsuit Save Settings", 760, 140);
        let report = recognize_bgra(&img, "en-US", &|| false).expect("recognize_bgra");
        let lower = report.text.to_ascii_lowercase();
        assert!(
            lower.contains("save") && lower.contains("settings"),
            "unexpected OCR output: {:?}",
            report.text
        );
        let hits = find_text_matches(&report.words, "Save Settings", 5);
        assert!(!hits.is_empty(), "expected bounding-box match for 'Save Settings'");
        assert!(hits[0].w > 20.0 && hits[0].h > 10.0);
    }

    #[test]
    fn missing_ocr_language_falls_back_with_warning() {
        let _ = super::super::init();
        let langs = list_ocr_languages().expect("list_ocr_languages");
        if langs.is_empty() {
            return;
        }
        let img = render_test_bitmap("Hello Local OCR", 520, 120);
        let report = recognize_bgra(&img, "zz-ZZ", &|| false).expect("fallback recognize");
        assert!(report.warning.is_some(), "expected warning for missing language zz-ZZ");
        assert!(report.text.to_ascii_lowercase().contains("hello"));
    }

    #[test]
    fn recognize_bgra_rejects_empty_and_cancelled_calls() {
        let empty = Bgra {
            width: 0,
            height: 0,
            data: Vec::new(),
        };
        assert!(recognize_bgra(&empty, "auto", &|| false).is_err());

        let tiny = Bgra {
            width: 16,
            height: 16,
            data: vec![255; 16 * 16 * 4],
        };
        assert!(recognize_bgra(&tiny, "auto", &|| true).is_err());
    }
}
