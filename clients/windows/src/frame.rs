//! Captured pixels to the frame that is sent, pure: D3D11 readback rows to a
//! packed BGRA image, the full-screen crop, the Private-mode composite (only
//! the target's own window captures on black, nothing else), downscaling,
//! and the 24-bit BGR rows the JPEG encoder takes.

/// Packed 8-bit BGRA, `width * 4` bytes per row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bgra {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Limit the longer edge before encoding. A second resize by the model
/// can put its pixel coordinates in a different space than the sent frame
/// (and the brain refuses frames over 16 MP).
pub const MAX_EDGE: u32 = 1920;
pub const CONFIRM_PREVIEW_W: u32 = 240;
pub const CONFIRM_PREVIEW_H: u32 = 108;

/// Extract a centered target preview crop (e.g. 240x108) around `(target_x, target_y)`
/// in frame pixel coordinates, padding out-of-bounds areas with dark canvas (#0C0D10),
/// and draw a Canopy orange (#FF6433) reticle ring around the intended click target.
pub fn crop_preview(src: &Bgra, target_x: f64, target_y: f64, out_w: u32, out_h: u32) -> Bgra {
    let w = out_w.max(1);
    let h = out_h.max(1);
    let mut data = vec![0u8; (w as usize) * (h as usize) * 4];
    for px in data.chunks_exact_mut(4) {
        // BGRA for #0C0D10
        px[0] = 0x10;
        px[1] = 0x0D;
        px[2] = 0x0C;
        px[3] = 0xFF;
    }
    let tx = target_x.round() as i64;
    let ty = target_y.round() as i64;
    let half_w = (w / 2) as i64;
    let half_h = (h / 2) as i64;
    let mut x0 = tx - half_w;
    let mut y0 = ty - half_h;
    if src.width > w {
        x0 = x0.clamp(0, (src.width - w) as i64);
    } else {
        x0 = tx - half_w;
    }
    if src.height > h {
        y0 = y0.clamp(0, (src.height - h) as i64);
    } else {
        y0 = ty - half_h;
    }

    for oy in 0..h {
        let sy = y0 + oy as i64;
        if sy < 0 || sy >= src.height as i64 {
            continue;
        }
        for ox in 0..w {
            let sx = x0 + ox as i64;
            if sx < 0 || sx >= src.width as i64 {
                continue;
            }
            let si = ((sy as usize) * (src.width as usize) + (sx as usize)) * 4;
            let di = ((oy as usize) * (w as usize) + (ox as usize)) * 4;
            data[di..di + 3].copy_from_slice(&src.data[si..si + 3]);
            data[di + 3] = 255;
        }
    }

    // Draw a crisp target ring + center dot at the exact target coordinate inside the crop.
    let cx = (tx - x0) as f64;
    let cy = (ty - y0) as f64;
    for oy in 0..h {
        for ox in 0..w {
            let dx = ox as f64 - cx;
            let dy = oy as f64 - cy;
            let d = (dx * dx + dy * dy).sqrt();
            let di = ((oy as usize) * (w as usize) + (ox as usize)) * 4;
            if (12.0..=15.0).contains(&d) {
                // Canopy orange #FF6433 in BGR
                data[di] = 0x33;
                data[di + 1] = 0x64;
                data[di + 2] = 0xFF;
                data[di + 3] = 0xFF;
            } else if (15.0..=16.5).contains(&d) || (10.5..12.0).contains(&d) {
                // Dark halo for contrast on bright backgrounds
                data[di] = 0x10;
                data[di + 1] = 0x0D;
                data[di + 2] = 0x0C;
                data[di + 3] = 0xFF;
            } else if d <= 2.2 {
                data[di] = 0x33;
                data[di + 1] = 0x64;
                data[di + 2] = 0xFF;
                data[di + 3] = 0xFF;
            }
        }
    }
    Bgra {
        width: w,
        height: h,
        data,
    }
}

/// Scale down until neither edge is over `max_edge` (box filter, aspect kept).
pub fn fit(src: Bgra, max_edge: u32) -> Bgra {
    let edge = max_edge.max(1);
    if src.height <= src.width.max(edge) || src.width == 0 {
        return downscale(src, edge);
    }
    // Fix the height directly. A narrow crop may already be one pixel wide.
    let width = ((src.width as u64 * edge as u64) / src.height as u64).max(1) as u32;
    resize(src, width, edge)
}

/// Whether a captured frame's content size has pixels to read. Windows
/// Graphics Capture sends 0x0 (or negative) sizes while a window is
/// minimized or being resized; such a frame is skipped.
pub fn has_pixels(width: i32, height: i32) -> bool {
    width > 0 && height > 0
}

impl Bgra {
    pub fn black(width: u32, height: u32) -> Bgra {
        let mut data = vec![0u8; width as usize * height as usize * 4];
        for px in data.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Bgra { width, height, data }
    }

    /// Rows of a mapped staging texture (`row_pitch` bytes apart, padded).
    pub fn from_rows(width: u32, height: u32, row_pitch: usize, src: &[u8]) -> Result<Bgra, String> {
        let row = width as usize * 4;
        if row_pitch < row || src.len() < row_pitch * (height as usize).saturating_sub(1) + row {
            return Err("capture: short texture readback".into());
        }
        let mut data = Vec::with_capacity(row * height as usize);
        for y in 0..height as usize {
            data.extend_from_slice(&src[y * row_pitch..y * row_pitch + row]);
        }
        Ok(Bgra { width, height, data })
    }

    fn px(&self, x: u32, y: u32) -> &[u8] {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        &self.data[i..i + 4]
    }
}

fn clamp_rect(r: [f64; 4], w: u32, h: u32) -> Option<[u32; 4]> {
    let x0 = r[0].floor().max(0.0) as i64;
    let y0 = r[1].floor().max(0.0) as i64;
    let x1 = ((r[0] + r[2]).ceil() as i64).min(w as i64);
    let y1 = ((r[1] + r[3]).ceil() as i64).min(h as i64);
    (x1 > x0 && y1 > y0).then_some([x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32])
}

/// The part of `src` (whose top-left pixel is at global `origin`) inside
/// `region` (global pixels).
pub fn crop(src: &Bgra, origin: [f64; 2], region: [f64; 4]) -> Result<Bgra, String> {
    let local = [region[0] - origin[0], region[1] - origin[1], region[2], region[3]];
    let [x, y, w, h] = clamp_rect(local, src.width, src.height).ok_or("capture: region outside the display")?;
    let mut data = Vec::with_capacity(w as usize * h as usize * 4);
    for row in y..y + h {
        let start = (row as usize * src.width as usize + x as usize) * 4;
        data.extend_from_slice(&src.data[start..start + w as usize * 4]);
    }
    Ok(Bgra {
        width: w,
        height: h,
        data,
    })
}

/// One captured window of the target: its pixels and where they sit
/// (global pixels, top-left), and the parts of it the plan keeps.
pub struct Layer<'a> {
    pub image: &'a Bgra,
    pub origin: [f64; 2],
    pub keep: [f64; 4],
}

/// Private mode: a black frame of `region`, with each layer's own pixels
/// painted inside its `keep` rect, bottom layer first. Pixels from anything
/// but these per-window captures never enter it.
pub fn composite(region: [f64; 4], layers: &[Layer]) -> Bgra {
    let w = region[2].round().max(1.0) as u32;
    let h = region[3].round().max(1.0) as u32;
    let mut out = Bgra::black(w, h);
    for l in layers {
        let local = [l.keep[0] - region[0], l.keep[1] - region[1], l.keep[2], l.keep[3]];
        let Some([x, y, kw, kh]) = clamp_rect(local, w, h) else {
            continue;
        };
        // Find contiguous source columns, then reuse each span across rows.
        let src_x = |ox: u32| region[0] + ox as f64 - l.origin[0];
        let mut ox = x;
        while ox < x + kw {
            let gx = src_x(ox);
            if !(0.0..l.image.width as f64).contains(&gx) {
                ox += 1;
                continue;
            }
            let sx = gx as u32;
            // Usually one run. With fractional origins the global-to-window
            // calculation can repeat or skip a column at a rounding boundary.
            let limit = (x + kw - ox).min(l.image.width - sx);
            let len = (1..limit).find(|&i| src_x(ox + i) as u32 != sx + i).unwrap_or(limit);
            let bytes = len as usize * 4;
            for oy in y..y + kh {
                let gy = region[1] + oy as f64 - l.origin[1];
                if !(0.0..l.image.height as f64).contains(&gy) {
                    continue;
                }
                let s = (gy as usize * l.image.width as usize + sx as usize) * 4;
                let d = (oy as usize * w as usize + ox as usize) * 4;
                let src = &l.image.data[s..s + bytes];
                let dst = &mut out.data[d..d + bytes];
                for (to, from) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                    to[..3].copy_from_slice(&from[..3]); // keep the frame opaque
                }
            }
            ox += len;
        }
    }
    out
}

/// Paint solid black over any global `[x, y, w, h]` rectangles that overlap
/// `img` (whose top-left pixel sits at global `origin`), keeping alpha opaque.
pub fn blackout_rects(img: &mut Bgra, origin: [f64; 2], rects: &[[f64; 4]]) {
    for r in rects {
        let local = [r[0] - origin[0], r[1] - origin[1], r[2], r[3]];
        let Some([x, y, w, h]) = clamp_rect(local, img.width, img.height) else {
            continue;
        };
        for oy in y..y + h {
            let start = (oy as usize * img.width as usize + x as usize) * 4;
            let row = &mut img.data[start..start + w as usize * 4];
            for px in row.chunks_exact_mut(4) {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
                px[3] = 255;
            }
        }
    }
}

/// Scale down to at most `max_width` wide (box filter), keeping the aspect.
pub fn downscale(src: Bgra, max_width: u32) -> Bgra {
    if src.width <= max_width {
        return src;
    }
    let w = max_width;
    let h = ((src.height as u64 * w as u64) / src.width as u64).max(1) as u32;
    resize(src, w, h)
}

fn resize(src: Bgra, w: u32, h: u32) -> Bgra {
    let mut data = vec![0u8; w as usize * h as usize * 4];
    for y in 0..h {
        let y0 = y as u64 * src.height as u64 / h as u64;
        let y1 = ((y as u64 + 1) * src.height as u64 / h as u64).max(y0 + 1);
        for x in 0..w {
            let x0 = x as u64 * src.width as u64 / w as u64;
            let x1 = ((x as u64 + 1) * src.width as u64 / w as u64).max(x0 + 1);
            let mut acc = [0u64; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let p = src.px(sx as u32, sy as u32);
                    for c in 0..4 {
                        acc[c] += p[c] as u64;
                    }
                }
            }
            let n = (y1 - y0) * (x1 - x0);
            let i = (y as usize * w as usize + x as usize) * 4;
            for c in 0..4 {
                data[i + c] = (acc[c] / n) as u8;
            }
        }
    }
    Bgra {
        width: w,
        height: h,
        data,
    }
}

/// 24-bit BGR rows (GUID_WICPixelFormat24bppBGR), each padded to 4 bytes.
/// Returns the stride and the buffer.
pub fn to_bgr24(src: &Bgra) -> (u32, Vec<u8>) {
    let stride = (src.width as usize * 3).div_ceil(4) * 4;
    let mut out = vec![0u8; stride * src.height as usize];
    for y in 0..src.height as usize {
        for x in 0..src.width as usize {
            let s = (y * src.width as usize + x) * 4;
            let d = y * stride + x * 3;
            out[d..d + 3].copy_from_slice(&src.data[s..s + 3]);
        }
    }
    (stride as u32, out)
}

/// Why Windows.Graphics.Capture cannot start, or None when it can (public
/// #1266, from public #1013). `session`: this process's Windows session id;
/// `supported`: what `GraphicsCaptureSession::IsSupported` returned. The
/// check's own error is kept: it used to read as "not supported", which on
/// Windows 11 sent people looking at their Windows version. Session 0 (an
/// SSH or service logon) has no desktop to capture.
pub fn capture_unavailable(session: Option<u32>, supported: Result<bool, String>) -> Option<String> {
    if session == Some(0) {
        return Some(
            "capture: this process runs in Windows session 0 (an SSH or service logon), which has no desktop \
             to capture. Run wingsuit-windows from a signed-in desktop session, or use --fake"
                .into(),
        );
    }
    match supported {
        Ok(true) => None,
        Ok(false) => Some(
            "capture: Windows says screen capture (Windows.Graphics.Capture) is not available in this session. \
             It needs Windows 10 1903 or later and a desktop with a display driver: a remote, virtual or \
             locked-down session (no GPU or Basic Display Adapter only, capture blocked by policy) can turn it \
             off. Run wingsuit-windows from the signed-in desktop of this PC, or use --fake to check the rest"
                .into(),
        ),
        Err(e) => Some(format!(
            "capture: the Windows.Graphics.Capture check failed: {e}. Run wingsuit-windows from the signed-in \
             desktop of this PC, and include this line if you report it"
        )),
    }
}

/// Conservative full-resolution Rec.601 luma differ for redacted frames.
/// Tracks every pixel so even a single 1x1 high-contrast UI change (cursor dot,
/// checkbox tick, typed char, status LED) triggers a dirty tile, while subtle
/// region shifts trigger via the tile-mean threshold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffKey {
    pub width: u32,
    pub height: u32,
    pub origin_x: i64,
    pub origin_y: i64,
    pub owner_pid: Option<u32>,
    pub owner_start: Option<u64>,
}

#[derive(Debug, Default)]
pub struct FrameDiffTracker {
    key: Option<DiffKey>,
    prev_luma: Vec<u8>,
}

impl FrameDiffTracker {
    /// Pixel delta >= 12/255 immediately marks its tile dirty (no missed 1px icons/text).
    pub const PIXEL_DIFF_THRESHOLD: u8 = 12;
    /// Mean absolute delta >= 2.0/255 across a tile marks subtle shading/hover changes dirty.
    pub const TILE_MEAN_THRESHOLD: f64 = 2.0;
    pub const TILE_SIZE: u32 = 32;

    /// Compare an ALREADY-REDACTED fitted `img` against the previous frame.
    /// Returns:
    /// - `None` when baseline is missing or key (size/origin/owner) changed (full frame).
    /// - `Some(vec![])` when zero tiles crossed either threshold (unchanged frame).
    /// - `Some(vec![x, y, w, h])` tight bounding box of dirty tiles in frame pixels.
    pub fn diff(&mut self, img: &Bgra, key: DiffKey) -> Option<Vec<i64>> {
        let w = img.width as usize;
        let h = img.height as usize;
        let count = w.saturating_mul(h);
        if count == 0 || img.data.len() < count * 4 {
            self.key = None;
            self.prev_luma.clear();
            return None;
        }
        let mut luma = Vec::with_capacity(count);
        for px in img.data[..count * 4].chunks_exact(4) {
            let y = ((px[0] as u32) * 29 + (px[1] as u32) * 150 + (px[2] as u32) * 77) >> 8;
            luma.push(y as u8);
        }

        let same_key = self.key.as_ref() == Some(&key) && self.prev_luma.len() == luma.len();
        if !same_key {
            self.key = Some(key);
            self.prev_luma = luma;
            return None;
        }

        let tile = Self::TILE_SIZE as usize;
        let tiles_x = w.div_ceil(tile);
        let tiles_y = h.div_ceil(tile);
        let mut min_x = usize::MAX;
        let mut min_y = usize::MAX;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        let mut any_dirty = false;

        for ty in 0..tiles_y {
            let y0 = ty * tile;
            let y1 = (y0 + tile).min(h);
            for tx in 0..tiles_x {
                let x0 = tx * tile;
                let x1 = (x0 + tile).min(w);
                let mut sum_diff: u64 = 0;
                let mut pixels: u64 = 0;
                let mut dirty = false;
                for y in y0..y1 {
                    let row = y * w;
                    for x in x0..x1 {
                        let idx = row + x;
                        let d = luma[idx].abs_diff(self.prev_luma[idx]);
                        if d >= Self::PIXEL_DIFF_THRESHOLD {
                            dirty = true;
                        }
                        sum_diff += d as u64;
                        pixels += 1;
                    }
                }
                if !dirty && pixels > 0 && (sum_diff as f64 / pixels as f64) >= Self::TILE_MEAN_THRESHOLD {
                    dirty = true;
                }
                if dirty {
                    any_dirty = true;
                    min_x = min_x.min(x0);
                    min_y = min_y.min(y0);
                    max_x = max_x.max(x1);
                    max_y = max_y.max(y1);
                }
            }
        }

        self.prev_luma = luma;
        if !any_dirty {
            Some(Vec::new())
        } else {
            Some(vec![
                min_x as i64,
                min_y as i64,
                (max_x - min_x) as i64,
                (max_y - min_y) as i64,
            ])
        }
    }

    pub fn reset(&mut self) {
        self.key = None;
        self.prev_luma.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_in_session_zero_names_the_session_not_the_windows_version() {
        let why = capture_unavailable(Some(0), Err("the specified service is not installed".into())).unwrap();
        assert!(why.contains("session 0"), "{why}");
        assert!(!why.contains("1903"), "{why}");
    }

    #[test]
    fn capture_reports_the_real_error_and_what_to_try() {
        assert_eq!(capture_unavailable(Some(7), Ok(true)), None);
        assert_eq!(capture_unavailable(None, Ok(true)), None);
        let off = capture_unavailable(Some(7), Ok(false)).unwrap();
        assert!(
            off.contains("not available in this session") && off.contains("--fake"),
            "{off}"
        );
        let why = capture_unavailable(Some(7), Err("Class not registered (0x80040154)".into())).unwrap();
        assert!(
            why.contains("0x80040154") && why.contains("check failed") && !why.contains("1903"),
            "{why}"
        );
        // A session id that cannot be read does not count as session 0.
        assert!(capture_unavailable(None, Ok(false)).unwrap().contains("not available"));
    }

    #[test]
    fn empty_capture_frames_have_no_pixels() {
        assert!(!has_pixels(0, 720));
        assert!(!has_pixels(1280, 0));
        assert!(!has_pixels(-1, -1));
        assert!(has_pixels(1280, 720));
    }

    #[test]
    fn fit_caps_the_height_of_portrait_frames() {
        // Capping only the width left the longer edge over the limit.
        for ((w, h), want) in [
            ((2160, 3840), (1080, 1920)), // was 1920x3413
            ((1600, 2560), (1200, 1920)), // was sent as it is
            ((1920, 2880), (1280, 1920)), // was sent as it is
            ((1, 2160), (1, 1920)),       // width cannot shrink any further
            ((2, 4096), (1, 1920)),
            ((1001, 3000), (640, 1920)), // round only the short edge
        ] {
            let out = fit(Bgra::black(w, h), MAX_EDGE);
            assert_eq!((out.width, out.height), want, "{w}x{h}");
        }
        // Landscape frames keep the size the width cap gave them.
        for ((w, h), want) in [
            ((3840, 2160), (1920, 1080)),
            ((3440, 1440), (1920, 803)),
            ((1920, 1080), (1920, 1080)),
            ((1080, 1920), (1080, 1920)),
        ] {
            let out = fit(Bgra::black(w, h), MAX_EDGE);
            assert_eq!((out.width, out.height), want, "{w}x{h}");
        }
    }

    #[test]
    fn fit_averages_rows_even_when_the_width_cannot_shrink() {
        let mut strip = Bgra::black(1, 4);
        for (i, px) in strip.data.chunks_exact_mut(4).enumerate() {
            px[0] = 20 * i as u8;
        }
        let out = fit(strip, 2);
        assert_eq!((out.width, out.height), (1, 2));
        assert_eq!(out.data, [10, 0, 0, 255, 50, 0, 0, 255]);
    }

    #[test]
    fn fit_keeps_both_edges_within_the_cap_and_the_aspect() {
        for w in 1..=40 {
            for h in 1..=40 {
                let src = Bgra::black(w, h);
                let out = fit(src.clone(), 16);
                let got = format!("{w}x{h} -> {}x{}", out.width, out.height);
                if w.max(h) <= 16 {
                    assert_eq!(out, src, "{got}");
                    continue;
                }
                if h <= w {
                    assert_eq!(out, downscale(src, 16), "{got}");
                }
                assert_eq!(out.width.max(out.height), 16, "{got}");
                assert!(out.width.min(out.height) >= 1, "{got}");
                let skew = (out.width * h).abs_diff(out.height * w);
                assert!(skew <= w.max(h), "{got}");
            }
        }
    }

    /// Frame pixel -> global point, the way the session maps a click on
    /// the frame it sent (`Mapping` in the core).
    fn click(region: [f64; 4], out: &Bgra, px: i64, py: i64) -> (f64, f64) {
        wingsuit_client_core::plan::Mapping {
            region,
            frame: [out.width, out.height],
        }
        .to_global(px, py)
        .unwrap()
    }

    #[test]
    fn clicks_on_a_fitted_portrait_frame_land_on_both_axes() {
        // A 2160x3840 portrait monitor to the right of a 1920-wide one. The
        // width-only cap sent this as 1920x3413, over the long-edge limit.
        let region = [1920.0, 0.0, 2160.0, 3840.0];
        let old = downscale(Bgra::black(2160, 3840), MAX_EDGE);
        assert_eq!((old.width, old.height), (1920, 3413));
        let out = fit(Bgra::black(2160, 3840), MAX_EDGE);
        assert_eq!((out.width, out.height), (1080, 1920));
        // Each frame pixel covers 2x2 screen pixels; its centre is +1.
        assert_eq!(click(region, &out, 0, 0), (1921.0, 1.0));
        assert_eq!(click(region, &out, 540, 960), (1920.0 + 1081.0, 1921.0));
        assert_eq!(click(region, &out, 1079, 1919), (1920.0 + 2159.0, 3839.0));
        // The bottom row of the frame reaches the bottom of the monitor,
        // and a point past the frame is refused rather than clamped.
        let map = wingsuit_client_core::plan::Mapping {
            region,
            frame: [out.width, out.height],
        };
        assert!(map.to_global(0, 1920).is_err());
        assert!(map.to_global(1080, 0).is_err());
        // A narrow crop that does not divide evenly keeps each axis on
        // its own scale: the last pixel still lands inside the region.
        let region = [0.0, 0.0, 1001.0, 3000.0];
        let out = fit(Bgra::black(1001, 3000), MAX_EDGE);
        assert_eq!((out.width, out.height), (640, 1920));
        let (x, y) = click(region, &out, 639, 1919);
        assert!(
            (1000.0..1001.0).contains(&x) && (2998.0..3000.0).contains(&y),
            "{x},{y}"
        );
    }

    #[test]
    fn clicks_on_a_landscape_frame_map_as_before() {
        // Landscape frames are fitted exactly as the width-only cap did.
        let region = [0.0, 0.0, 3840.0, 2160.0];
        let out = fit(Bgra::black(3840, 2160), MAX_EDGE);
        assert_eq!(out, downscale(Bgra::black(3840, 2160), MAX_EDGE));
        assert_eq!((out.width, out.height), (1920, 1080));
        assert_eq!(click(region, &out, 0, 0), (1.0, 1.0));
        assert_eq!(click(region, &out, 960, 540), (1921.0, 1081.0));
        assert_eq!(click(region, &out, 1919, 1079), (3839.0, 2159.0));
        // A 1920x1080 screen is sent as it is: one frame pixel per point.
        let region = [-1920.0, 0.0, 1920.0, 1080.0];
        let out = fit(Bgra::black(1920, 1080), MAX_EDGE);
        assert_eq!((out.width, out.height), (1920, 1080));
        assert_eq!(click(region, &out, 100, 200), (-1820.0 + 0.5, 200.5));
    }

    fn solid(w: u32, h: u32, bgr: [u8; 3]) -> Bgra {
        let mut b = Bgra::black(w, h);
        for px in b.data.chunks_exact_mut(4) {
            px[..3].copy_from_slice(&bgr);
        }
        b
    }

    #[test]
    fn readback_strips_row_padding() {
        let mut rows = vec![0u8; 2 * 16];
        rows[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        rows[16..24].copy_from_slice(&[9, 10, 11, 12, 13, 14, 15, 16]);
        let b = Bgra::from_rows(2, 2, 16, &rows).unwrap();
        assert_eq!(b.data, (1..=16).collect::<Vec<u8>>());
        assert!(Bgra::from_rows(2, 2, 4, &rows).is_err());
        assert!(Bgra::from_rows(2, 3, 16, &rows).is_err());
    }

    #[test]
    fn crop_takes_the_region_from_a_display_with_an_origin() {
        let mut d = solid(4, 2, [0, 0, 0]);
        let (x, y, width) = (3, 1, 4);
        d.data[(y * width + x) * 4] = 77; // pixel (3, 1)
        let c = crop(&d, [-4.0, 0.0], [-1.0, 1.0, 1.0, 1.0]).unwrap();
        assert_eq!((c.width, c.height, c.data[0]), (1, 1, 77));
        assert!(crop(&d, [0.0, 0.0], [10.0, 10.0, 5.0, 5.0]).is_err());
    }

    #[test]
    fn composite_holds_only_the_target_windows_on_black() {
        let red = solid(4, 4, [0, 0, 255]);
        let blue = solid(4, 4, [255, 0, 0]);
        // Region 10x6 at (100, 100). Red window at (101, 101), blue at (104, 102) on top of it.
        let layers = [
            Layer {
                image: &red,
                origin: [101.0, 101.0],
                keep: [101.0, 101.0, 4.0, 4.0],
            },
            Layer {
                image: &blue,
                origin: [104.0, 102.0],
                keep: [104.0, 102.0, 4.0, 4.0],
            },
        ];
        let out = composite([100.0, 100.0, 10.0, 6.0], &layers);
        let at = |x: usize, y: usize| out.data[(y * 10 + x) * 4..(y * 10 + x) * 4 + 3].to_vec();
        assert_eq!((out.width, out.height), (10, 6));
        assert_eq!(at(0, 0), vec![0, 0, 0], "padding is black");
        assert_eq!(at(1, 1), vec![0, 0, 255]);
        assert_eq!(at(4, 2), vec![255, 0, 0], "upper window wins");
        assert_eq!(at(9, 0), vec![0, 0, 0]);
        // A keep rect larger than the capture: the uncaptured part stays black.
        let small = solid(1, 1, [9, 9, 9]);
        let out = composite(
            [0.0, 0.0, 3.0, 1.0],
            &[Layer {
                image: &small,
                origin: [0.0, 0.0],
                keep: [0.0, 0.0, 3.0, 1.0],
            }],
        );
        assert_eq!(&out.data[..3], &[9, 9, 9]);
        assert_eq!(&out.data[4..7], &[0, 0, 0]);
    }

    #[test]
    fn composite_keeps_lower_pixels_outside_the_upper_capture() {
        let region = [-3.0, -1.0, 5.0, 3.0];
        let lower = solid(5, 3, [9, 7, 8]);
        let mut upper = solid(3, 2, [0, 7, 8]);
        for (i, pixel) in upper.data.chunks_exact_mut(4).enumerate() {
            pixel[0] = i as u8 + 1;
            pixel[3] = 0;
        }
        // The upper window's keep rect is larger than its captured pixels.
        let layers = [
            Layer {
                image: &lower,
                origin: [-3.0, -1.0],
                keep: region,
            },
            Layer {
                image: &upper,
                origin: [-2.0, -1.0],
                keep: region,
            },
        ];
        let out = composite(region, &layers);
        let expected = [9, 1, 2, 3, 9, 9, 4, 5, 6, 9, 9, 9, 9, 9, 9];
        let pixels: Vec<_> = expected.into_iter().flat_map(|blue| [blue, 7, 8, 255]).collect();
        assert_eq!(out.data, pixels);
    }

    #[test]
    fn composite_keeps_the_pixel_mapping_at_fractional_origins() {
        let mut image = solid(7, 1, [0, 0, 0]);
        for (i, pixel) in image.data.chunks_exact_mut(4).enumerate() {
            pixel[0] = i as u8 + 1;
        }
        let layer = Layer {
            image: &image,
            origin: [0.1, 0.0],
            keep: [1.1, 0.0, 5.0, 1.0],
        };
        // At x=4, (0.1 + 4) - 0.1 rounds just below 4, repeating column 3.
        let out = composite([0.1, 0.0, 7.0, 1.0], &[layer]);
        let blue: Vec<_> = out.data.chunks_exact(4).map(|p| p[0]).collect();
        assert_eq!(blue, [0, 2, 3, 4, 4, 6, 0]);
    }

    /// The per-pixel compositor `composite` replaced: one window lookup per
    /// pixel. The column runs must give the same bytes.
    fn composite_per_pixel(region: [f64; 4], layers: &[Layer]) -> Bgra {
        let w = region[2].round().max(1.0) as u32;
        let h = region[3].round().max(1.0) as u32;
        let mut out = Bgra::black(w, h);
        for l in layers {
            let local = [l.keep[0] - region[0], l.keep[1] - region[1], l.keep[2], l.keep[3]];
            let Some([x, y, kw, kh]) = clamp_rect(local, w, h) else {
                continue;
            };
            for oy in y..y + kh {
                for ox in x..x + kw {
                    let gx = region[0] + ox as f64 - l.origin[0];
                    let gy = region[1] + oy as f64 - l.origin[1];
                    if gx < 0.0 || gy < 0.0 || gx >= l.image.width as f64 || gy >= l.image.height as f64 {
                        continue;
                    }
                    let src = l.image.px(gx as u32, gy as u32);
                    let i = (oy as usize * w as usize + ox as usize) * 4;
                    out.data[i..i + 3].copy_from_slice(&src[..3]);
                }
            }
        }
        out
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        /// A whole number in [-span, span] plus a fraction. Region and
        /// origins share these fractions, so global-to-window positions land
        /// just below or above whole columns as often as they do on screen.
        fn coord(&mut self, span: u64) -> f64 {
            const FRACTIONS: [f64; 8] = [0.0, 0.0, 0.1, 0.2, 0.25, 0.3, 0.7, 0.9];
            let whole = (self.next() % (2 * span + 1)) as f64 - span as f64;
            whole + FRACTIONS[(self.next() % 8) as usize]
        }
    }

    #[test]
    fn composite_matches_the_per_pixel_mapping_on_random_layouts() {
        let mut r = Rng(0x9e37_79b9_7f4a_7c15);
        for _ in 0..2_000 {
            let region = [
                r.coord(50),
                r.coord(50),
                r.coord(30).abs() + 1.0,
                r.coord(20).abs() + 1.0,
            ];
            let images: Vec<Bgra> = (0..1 + r.next() % 3)
                .map(|_| {
                    let (w, h) = (1 + r.next() % 40, 1 + r.next() % 30);
                    let data = (0..w * h * 4).map(|_| r.next() as u8).collect();
                    Bgra {
                        width: w as u32,
                        height: h as u32,
                        data,
                    }
                })
                .collect();
            let layers: Vec<Layer> = images
                .iter()
                .map(|image| Layer {
                    image,
                    origin: [r.coord(60), r.coord(60)],
                    keep: [r.coord(60), r.coord(60), r.coord(45).abs(), r.coord(45).abs()],
                })
                .collect();
            assert_eq!(
                composite(region, &layers).data,
                composite_per_pixel(region, &layers).data,
                "region {region:?}"
            );
        }
    }

    #[test]
    fn downscale_keeps_aspect_and_averages() {
        let mut b = solid(4, 2, [0, 0, 0]);
        b.data[0] = 200; // (0,0) blue 200
        let d = downscale(b.clone(), 2);
        assert_eq!((d.width, d.height), (2, 1));
        assert_eq!(d.data[0], 50, "four pixels averaged");
        assert_eq!(downscale(b.clone(), 1920), b, "small frames untouched");
    }

    #[test]
    fn bgr24_rows_are_padded_to_four_bytes() {
        let (stride, buf) = to_bgr24(&solid(3, 2, [1, 2, 3]));
        assert_eq!(stride, 12);
        assert_eq!(&buf[..9], &[1, 2, 3, 1, 2, 3, 1, 2, 3]);
        assert_eq!(buf.len(), 24);
    }

    #[test]
    fn blackout_rects_paints_only_overlapping_region_black() {
        let mut img = solid(4, 3, [10, 20, 30]);
        blackout_rects(
            &mut img,
            [100.0, 200.0],
            &[[101.0, 201.0, 2.0, 2.0], [90.0, 90.0, 5.0, 5.0]],
        );
        assert_eq!(img.px(0, 0), &[10, 20, 30, 255]);
        assert_eq!(img.px(1, 1), &[0, 0, 0, 255]);
        assert_eq!(img.px(2, 2), &[0, 0, 0, 255]);
        assert_eq!(img.px(3, 2), &[10, 20, 30, 255]);
    }

    #[test]
    fn crop_preview_centers_clamps_and_draws_canopy_ring() {
        let img = solid(400, 300, [40, 80, 120]);
        let preview = crop_preview(&img, 200.0, 150.0, CONFIRM_PREVIEW_W, CONFIRM_PREVIEW_H);
        assert_eq!((preview.width, preview.height), (240, 108));
        // Far corner keeps background pixel.
        assert_eq!(preview.px(2, 2), &[40, 80, 120, 255]);
        // Center dot and ring (radius ~13px) are Canopy orange (#FF6433 -> BGR 0x33,0x64,0xFF).
        assert_eq!(preview.px(120, 54), &[0x33, 0x64, 0xFF, 0xFF]);
        assert_eq!(preview.px(133, 54), &[0x33, 0x64, 0xFF, 0xFF]);

        // Edge target clamps cleanly within image bounds.
        let edge = crop_preview(&img, 10.0, 8.0, CONFIRM_PREVIEW_W, CONFIRM_PREVIEW_H);
        assert_eq!((edge.width, edge.height), (240, 108));
        assert_eq!(edge.px(10, 8), &[0x33, 0x64, 0xFF, 0xFF]);
        assert_eq!(edge.px(238, 106), &[40, 80, 120, 255]);
    }

    #[test]
    fn frame_diff_tracker_detects_single_pixel_subtle_shift_and_ignores_identical() {
        let mut tracker = FrameDiffTracker::default();
        let key = DiffKey {
            width: 128,
            height: 96,
            origin_x: 0,
            origin_y: 0,
            owner_pid: None,
            owner_start: None,
        };
        let base = solid(128, 96, [40, 40, 40]);

        // First frame establishes baseline (full frame => None).
        assert_eq!(tracker.diff(&base, key.clone()), None);
        // Identical frame => empty dirty rect [].
        assert_eq!(tracker.diff(&base, key.clone()), Some(vec![]));

        // Single sharp 1x1 pixel change (e.g., dot/caret/status LED) MUST be caught.
        let mut one_px = base.clone();
        let idx = (50 * 128 + 70) * 4;
        one_px.data[idx] = 200;
        one_px.data[idx + 1] = 200;
        one_px.data[idx + 2] = 200;
        assert_eq!(tracker.diff(&one_px, key.clone()), Some(vec![64, 32, 32, 32]));

        // Subtle uniform +4 hover tint inside one tile (below 1px threshold 12, above mean 2.0) MUST be caught.
        let mut hover = one_px.clone();
        for y in 0..32 {
            for x in 0..32 {
                let i = (y * 128 + x) * 4;
                hover.data[i] = 44;
                hover.data[i + 1] = 44;
                hover.data[i + 2] = 44;
            }
        }
        assert_eq!(tracker.diff(&hover, key.clone()), Some(vec![0, 0, 32, 32]));

        // Tiny imperceptible ±1 shimmer everywhere MUST stay unchanged ([]).
        let mut shimmer = hover.clone();
        for px in shimmer.data.chunks_exact_mut(4) {
            px[0] = px[0].saturating_add(1);
            px[1] = px[1].saturating_add(1);
            px[2] = px[2].saturating_add(1);
        }
        assert_eq!(tracker.diff(&shimmer, key.clone()), Some(vec![]));

        // Owner or origin change resets cache and emits full frame (None).
        let mut new_owner = key.clone();
        new_owner.owner_pid = Some(1234);
        assert_eq!(tracker.diff(&shimmer, new_owner), None);

        // Monitor origin shift resets cache and emits full frame (None).
        let mut moved_origin = key.clone();
        moved_origin.origin_x = 1920;
        assert_eq!(tracker.diff(&shimmer, moved_origin), None);

        // Re-baseline at moved origin, then resize resets cache and emits full frame (None).
        let resized = solid(160, 96, [40, 40, 40]);
        let mut resized_key = key.clone();
        resized_key.width = 160;
        assert_eq!(tracker.diff(&resized, resized_key), None);
    }

    #[test]
    fn frame_diff_tracker_after_blackout_never_leaks_redacted_pixels() {
        let mut tracker = FrameDiffTracker::default();
        let key = DiffKey {
            width: 128,
            height: 96,
            origin_x: 0,
            origin_y: 0,
            owner_pid: None,
            owner_start: None,
        };
        let mask = [[32.0, 32.0, 32.0, 32.0]];
        let mut frame1 = solid(128, 96, [40, 40, 40]);
        // Secret text pixel inside the password box changes between frames.
        frame1.data[(40 * 128 + 40) * 4] = 250;
        blackout_rects(&mut frame1, [0.0, 0.0], &mask);
        assert_eq!(tracker.diff(&frame1, key.clone()), None);

        let mut frame2 = solid(128, 96, [40, 40, 40]);
        frame2.data[(40 * 128 + 40) * 4] = 10;
        blackout_rects(&mut frame2, [0.0, 0.0], &mask);
        assert_eq!(
            tracker.diff(&frame2, key),
            Some(vec![]),
            "changes strictly inside redacted password rect must never leak via changed_rect"
        );
    }
}
