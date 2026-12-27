//! Safe local screenshot saving to `%USERPROFILE%\Pictures\Wingsuit`.
//!
//! Uses non-overwrite `create_new(true)`, validates PNG output via WIC,
//! respects Private App capture isolation, and honors `WDA_EXCLUDEFROMCAPTURE`
//! so Wingsuit's own overlay never appears in saved screenshots. Never uploads.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use wingsuit_client_core::backend::Capture;

use super::{capture, jpeg};
use crate::frame::Bgra;

pub fn screenshots_dir() -> Result<PathBuf, String> {
    let base = std::env::var_os("USERPROFILE")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .ok_or("USERPROFILE is not set")?;
    Ok(base.join("Pictures").join("Wingsuit"))
}

/// Write PNG bytes without ever overwriting an existing file.
pub fn write_png_unique(dir: &Path, png_bytes: &[u8], stamp_ms: u64) -> Result<PathBuf, String> {
    if png_bytes.len() < 8 || &png_bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err("Invalid PNG data; screenshot not saved.".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create screenshot folder: {e}"))?;
    for attempt in 0..20u32 {
        let name = if attempt == 0 {
            format!("Wingsuit-{stamp_ms}.png")
        } else {
            format!("Wingsuit-{stamp_ms}-{attempt}.png")
        };
        let path = dir.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(png_bytes)
                    .map_err(|e| format!("Failed writing screenshot: {e}"))?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Cannot create screenshot file: {e}")),
        }
    }
    Err("Could not allocate a unique screenshot filename.".into())
}

/// Capture the active monitor (or bound Private App) via `WinCapture` and save locally as PNG.
pub fn save_local_screenshot(target_app: Option<&str>) -> Result<PathBuf, String> {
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
        (wingsuit_client_core::privacy::CaptureScope::FullScreen { display: 1 }, 1)
    };
    let di = displays
        .iter()
        .find(|d| d.id == display)
        .or_else(|| displays.first())
        .ok_or("No monitor found for screenshot.")?;
    let bounds = [
        di.origin[0],
        di.origin[1],
        di.width_pt,
        di.height_pt,
    ];
    let plan = wingsuit_client_core::privacy::plan_capture(&scope, bounds, &windows)
        .map_err(|r| format!("Screenshot refused: {r:?}"))?;
    let frame = cap.grab(display, &plan)?;
    let encoder = jpeg::Jpeg::new()?;
    let decoded: Bgra = encoder.decode(&frame.jpeg)?;
    let png = encoder.encode_png(&decoded)?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let dir = screenshots_dir()?;
    write_png_unique(&dir, &png, ts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_png_unique_never_overwrites_and_rejects_bad_bytes() {
        let dir = std::env::temp_dir().join(format!("wingsuit-shot-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let valid_png = b"\x89PNG\r\n\x1a\nfake-png-body";
        let p1 = write_png_unique(&dir, valid_png, 12345).unwrap();
        let p2 = write_png_unique(&dir, valid_png, 12345).unwrap();
        assert_ne!(p1, p2, "second save at same timestamp must allocate a unique file");
        assert!(p1.is_file() && p2.is_file());
        assert!(write_png_unique(&dir, b"not-a-png", 12345).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wic_png_roundtrip_produces_valid_png_signature() {
        let _ = super::super::init();
        let Ok(enc) = jpeg::Jpeg::new() else {
            return;
        };
        let img = Bgra {
            width: 8,
            height: 8,
            data: vec![0xFFu8; 8 * 8 * 4],
        };
        let png = enc.encode_png(&img).expect("encode PNG via WIC");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }
}
