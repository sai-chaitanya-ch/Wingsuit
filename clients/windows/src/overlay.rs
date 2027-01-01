//! OS-neutral visual overlay model, protocol draw-line parser, multi-monitor
//! coordinate math, Kinetic Canopy styling, and premultiplied-BGRA anti-aliased
//! software rasterizer.
//!
//! Designed so every coordinate transform, clipping rule, limit check, and
//! rendered primitive is unit-tested on any OS without a window server.

use std::collections::VecDeque;

use wingsuit_client_core::plan::Mapping;

pub const MAX_OVERLAY_ITEMS: usize = 24;
pub const MAX_KEPT_ITEMS: usize = 8;
pub const DEFAULT_TTL_MS: u64 = 8_000;
pub const RIPPLE_DURATION_MS: u64 = 520;
pub const MAX_STEP_NUMBER: u8 = 99;

/// Kinetic Canopy palette (straight RGBA).
pub const COLOR_CANOPY: [u8; 4] = [0xFF, 0x64, 0x33, 0xFF]; // #FF6433
pub const COLOR_AMBER: [u8; 4] = [0xFB, 0xBF, 0x24, 0xFF]; // #FBBF24
pub const COLOR_EMERALD: [u8; 4] = [0x34, 0xD3, 0x99, 0xFF]; // #34D399
pub const COLOR_OBSIDIAN_BG: [u8; 4] = [0x0C, 0x0D, 0x10, 0xE6]; // #0C0D10 @ 90%
pub const COLOR_TEXT_WHITE: [u8; 4] = [0xF5, 0xF5, 0xF7, 0xFF];
pub const COLOR_RED: [u8; 4] = [0xF8, 0x71, 0x71, 0xFF];

/// Physical desktop monitor description (virtual-desktop physical pixels).
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayMonitor {
    pub id: u32,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
    pub scale: f64,
    pub is_primary: bool,
}

impl OverlayMonitor {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= f64::from(self.left)
            && y >= f64::from(self.top)
            && x < f64::from(self.left + self.width)
            && y < f64::from(self.top + self.height)
    }

    pub fn rect(&self) -> OverlayRect {
        OverlayRect {
            x: f64::from(self.left),
            y: f64::from(self.top),
            w: f64::from(self.width),
            h: f64::from(self.height),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl OverlayRect {
    pub fn right(self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(self) -> f64 {
        self.y + self.h
    }

    pub fn intersect(self, other: OverlayRect) -> Option<OverlayRect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        if x1 > x0 && y1 > y0 {
            Some(OverlayRect {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            })
        } else {
            None
        }
    }
}

/// Convert a frame-pixel coordinate to global physical desktop coordinates.
pub fn frame_to_screen(fx: f64, fy: f64, mapping: &Mapping) -> Option<(f64, f64)> {
    let [fw, fh] = mapping.frame;
    if fw == 0 || fh == 0 || !fx.is_finite() || !fy.is_finite() {
        return None;
    }
    let gx = mapping.region[0] + (fx / f64::from(fw)) * mapping.region[2];
    let gy = mapping.region[1] + (fy / f64::from(fh)) * mapping.region[3];
    Some((gx, gy))
}

/// Convert a frame-pixel rectangle to global physical desktop coordinates.
pub fn frame_rect_to_screen(fx: f64, fy: f64, fw: f64, fh: f64, mapping: &Mapping) -> Option<OverlayRect> {
    let (x0, y0) = frame_to_screen(fx, fy, mapping)?;
    let (x1, y1) = frame_to_screen(fx + fw, fy + fh, mapping)?;
    Some(OverlayRect {
        x: x0.min(x1),
        y: y0.min(y1),
        w: (x1 - x0).abs().max(2.0),
        h: (y1 - y0).abs().max(2.0),
    })
}

/// Return the monitor containing global point `(x, y)`, falling back to primary or first.
pub fn monitor_for_point(monitors: &[OverlayMonitor], x: f64, y: f64) -> Option<&OverlayMonitor> {
    monitors
        .iter()
        .find(|m| m.contains(x, y))
        .or_else(|| monitors.iter().find(|m| m.is_primary))
        .or_else(|| monitors.first())
}

/// Clamp a point to remain inside `bounds`.
pub fn clamp_point(x: f64, y: f64, bounds: OverlayRect) -> (f64, f64) {
    (
        x.clamp(bounds.x, bounds.right().max(bounds.x)),
        y.clamp(bounds.y, bounds.bottom().max(bounds.y)),
    )
}

/// Scale a logical DIP measurement by monitor DPI scale factor.
pub fn dip_to_px(dip: f64, scale: f64) -> f64 {
    let s = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    dip * s
}

/// Parse named or `#RRGGBB[AA]` draw color strings.
pub fn parse_color(spec: &str) -> [u8; 4] {
    let s = spec.trim().to_ascii_lowercase();
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 || hex.len() == 8 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok();
            let g = u8::from_str_radix(&hex[2..4], 16).ok();
            let b = u8::from_str_radix(&hex[4..6], 16).ok();
            let a = if hex.len() == 8 {
                u8::from_str_radix(&hex[6..8], 16).ok()
            } else {
                Some(255)
            };
            if let (Some(r), Some(g), Some(b), Some(a)) = (r, g, b, a) {
                return [r, g, b, a.max(0x40)];
            }
        }
    }
    match s.as_str() {
        "red" => [0xF8, 0x71, 0x71, 0xFF],
        "orange" | "canopy" => COLOR_CANOPY,
        "yellow" | "amber" => COLOR_AMBER,
        "green" | "emerald" => COLOR_EMERALD,
        "mint" => [0x34, 0xD3, 0x99, 0xFF],
        "teal" => [0x2D, 0xD4, 0xBF, 0xFF],
        "cyan" => [0x22, 0xD3, 0xEE, 0xFF],
        "blue" => [0x60, 0xA5, 0xFA, 0xFF],
        "indigo" => [0x81, 0x8C, 0xF8, 0xFF],
        "purple" => [0xA7, 0x8B, 0xFA, 0xFF],
        "pink" => [0xF4, 0x72, 0xB6, 0xFF],
        "gray" | "grey" => [0x9C, 0xA3, 0xAF, 0xFF],
        "white" => COLOR_TEXT_WHITE,
        "black" => [0x0C, 0x0D, 0x10, 0xFF],
        _ => COLOR_CANOPY,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum OverlayShape {
    Point {
        x: f64,
        y: f64,
        label: Option<String>,
    },
    Circle {
        x: f64,
        y: f64,
        r: f64,
        label: Option<String>,
    },
    Ellipse {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        label: Option<String>,
    },
    Highlight {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        label: Option<String>,
    },
    Line {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    Arrow {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        straight: bool,
        label: Option<String>,
    },
    StepBadge {
        step: u8,
        x: f64,
        y: f64,
        label: Option<String>,
    },
    Label {
        x: f64,
        y: f64,
        text: String,
    },
    Ripple {
        x: f64,
        y: f64,
        started_ms: u64,
        duration_ms: u64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct OverlayItem {
    pub id: String,
    pub cmd_id: String,
    pub shape: OverlayShape,
    pub color: [u8; 4],
    pub stroke_width: f64,
    pub keep: bool,
    pub created_ms: u64,
    pub expires_ms: Option<u64>,
    pub clip_rect: Option<OverlayRect>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CursorCompanion {
    pub x: f64,
    pub y: f64,
    pub label: Option<String>,
    pub color: [u8; 4],
    pub clip_rect: Option<OverlayRect>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConfirmAnchor {
    pub confirm_id: String,
    pub x: f64,
    pub y: f64,
    pub summary: String,
    pub clip_rect: Option<OverlayRect>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DrawCommand {
    Add(OverlayItem),
    EraseId(String),
    Clear,
    NoOp,
}

/// Tokenize draw-line arguments honoring quoted strings (`"..."` / `'...'`).
fn tokenize_draw(rest: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = rest.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == ',') {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let q = chars[i];
        if q == '"' || q == '\'' {
            let mut buf = String::new();
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    match chars[i + 1] {
                        'n' => buf.push('\n'),
                        't' => buf.push('\t'),
                        c => buf.push(c),
                    }
                    i += 2;
                } else if chars[i] == q {
                    i += 1;
                    break;
                } else {
                    buf.push(chars[i]);
                    i += 1;
                }
            }
            out.push(format!("\"{buf}\""));
        } else {
            let start = i;
            while i < chars.len() && !chars[i].is_whitespace() && chars[i] != ',' {
                i += 1;
            }
            out.push(chars[start..i].iter().collect());
        }
    }
    out
}

fn unquote_tok(tok: &str) -> Option<String> {
    tok.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .map(str::to_string)
}

fn parse_num(tok: &str) -> Option<f64> {
    let v = tok.parse::<f64>().ok()?;
    v.is_finite().then_some(v)
}

/// Parse a Wingsuit protocol draw/point command line into global physical screen coordinates.
pub fn parse_draw_line(
    cmd_id: &str,
    raw: &str,
    mapping: Option<&Mapping>,
    element_rect: Option<[f64; 4]>,
    clip_rect: Option<OverlayRect>,
    now_ms: u64,
    next_id: u64,
) -> Result<DrawCommand, String> {
    let trimmed = raw.trim();
    let end = trimmed
        .find(|c: char| !(c.is_ascii_alphabetic() || c == '_'))
        .unwrap_or(trimmed.len());
    let (verb_raw, rest) = trimmed.split_at(end);
    let verb_lc = verb_raw.to_ascii_lowercase();
    let verb = match verb_lc.as_str() {
        "rect" | "rectangle" => "box",
        "oval" => "ellipse",
        "highlighter" => "marker",
        "badge" => "step",
        "eraser" => "erase",
        "callout" => "card",
        other => other,
    };
    if verb == "clear" {
        return Ok(DrawCommand::Clear);
    }

    let toks = tokenize_draw(rest);
    if verb == "erase" {
        if let Some(id_tok) = toks.iter().find(|t| t.starts_with('@')) {
            return Ok(DrawCommand::EraseId(id_tok[1..].to_string()));
        }
        return Ok(DrawCommand::Clear);
    }

    // Parse optional trailing flags (@id, color=..., width=..., keep, straight).
    let mut id: Option<String> = None;
    let mut color = COLOR_CANOPY;
    let mut stroke_width = 3.0;
    let mut keep = false;
    let mut straight = false;
    let mut positional: Vec<String> = Vec::new();
    for tok in toks {
        if let Some(v) = tok.strip_prefix('@') {
            if !v.is_empty() {
                id = Some(v.chars().take(24).collect());
            }
        } else if let Some(v) = tok.strip_prefix("id=") {
            if !v.is_empty() {
                id = Some(v.chars().take(24).collect());
            }
        } else if let Some(v) = tok.strip_prefix("color=") {
            color = parse_color(v);
        } else if let Some(v) = tok.strip_prefix("width=") {
            if let Some(w) = parse_num(v) {
                stroke_width = w.clamp(1.0, 24.0);
            }
        } else if tok.eq_ignore_ascii_case("keep") {
            keep = true;
        } else if tok.eq_ignore_ascii_case("straight") {
            straight = true;
        } else if tok.starts_with("speed=") || tok.starts_with("icon=") {
            continue;
        } else {
            positional.push(tok);
        }
    }

    let map_ref = mapping.ok_or_else(|| "no_frame_mapping".to_string())?;
    let elem_screen = element_rect.and_then(|[x, y, w, h]| frame_rect_to_screen(x, y, w, h, map_ref));
    let mut nums: Vec<f64> = Vec::new();
    let mut label: Option<String> = None;
    for tok in &positional {
        if let Some(s) = unquote_tok(tok) {
            let clean: String = s.chars().take(180).collect();
            if !clean.is_empty() {
                label = Some(clean);
            }
        } else if tok.starts_with('#') && tok[1..].bytes().all(|b| b.is_ascii_digit()) {
            // Element anchor handled via `element_rect`.
        } else if let Some(n) = parse_num(tok) {
            nums.push(n);
        }
    }

    let shape = match verb {
        "point" => {
            let (x, y) = if let Some(r) = elem_screen {
                (r.x + r.w / 2.0, r.y + r.h / 2.0)
            } else if nums.len() >= 2 {
                frame_to_screen(nums[0], nums[1], map_ref).ok_or("bad_command: invalid point")?
            } else {
                return Err("bad_command: point needs X Y or #N".into());
            };
            OverlayShape::Point { x, y, label }
        }
        "circle" => {
            if let Some(r) = elem_screen {
                let rad = (r.w.max(r.h) * 0.55).max(16.0);
                OverlayShape::Circle {
                    x: r.x + r.w / 2.0,
                    y: r.y + r.h / 2.0,
                    r: rad,
                    label,
                }
            } else if nums.len() >= 3 {
                let (x, y) = frame_to_screen(nums[0], nums[1], map_ref).ok_or("bad_command: invalid circle")?;
                let sx = map_ref.region[2] / f64::from(map_ref.frame[0].max(1));
                OverlayShape::Circle {
                    x,
                    y,
                    r: (nums[2].abs() * sx).max(6.0),
                    label,
                }
            } else {
                return Err("bad_command: circle needs X Y R or #N".into());
            }
        }
        "ellipse" => {
            if let Some(r) = elem_screen {
                OverlayShape::Ellipse {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                    label,
                }
            } else if nums.len() >= 4 {
                let r = frame_rect_to_screen(nums[0], nums[1], nums[2], nums[3], map_ref)
                    .ok_or("bad_command: invalid ellipse")?;
                OverlayShape::Ellipse {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                    label,
                }
            } else {
                return Err("bad_command: ellipse needs X Y W H or #N".into());
            }
        }
        "box" | "highlight" => {
            if let Some(r) = elem_screen {
                OverlayShape::Highlight {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                    label,
                }
            } else if nums.len() >= 4 {
                let r = frame_rect_to_screen(nums[0], nums[1], nums[2], nums[3], map_ref)
                    .ok_or("bad_command: invalid highlight")?;
                OverlayShape::Highlight {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                    label,
                }
            } else {
                return Err(format!("bad_command: {verb} needs X Y W H or #N"));
            }
        }
        "line" => {
            if nums.len() < 4 {
                return Err("bad_command: line needs X1 Y1 X2 Y2".into());
            }
            let (x1, y1) = frame_to_screen(nums[0], nums[1], map_ref).ok_or("bad_command: invalid line start")?;
            let (x2, y2) = frame_to_screen(nums[2], nums[3], map_ref).ok_or("bad_command: invalid line end")?;
            OverlayShape::Line { x1, y1, x2, y2 }
        }
        "arrow" => {
            if let Some(r) = elem_screen {
                let (x2, y2) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                OverlayShape::Arrow {
                    x1: x2 - 96.0,
                    y1: y2 - 64.0,
                    x2,
                    y2,
                    straight,
                    label,
                }
            } else if nums.len() >= 4 {
                let (x1, y1) = frame_to_screen(nums[0], nums[1], map_ref).ok_or("bad_command: invalid arrow start")?;
                let (x2, y2) = frame_to_screen(nums[2], nums[3], map_ref).ok_or("bad_command: invalid arrow end")?;
                OverlayShape::Arrow {
                    x1,
                    y1,
                    x2,
                    y2,
                    straight,
                    label,
                }
            } else {
                return Err("bad_command: arrow needs X1 Y1 X2 Y2 or #N".into());
            }
        }
        "step" => {
            if nums.is_empty() {
                return Err("bad_command: step needs K X Y or K #N".into());
            }
            let step = nums[0].round().clamp(1.0, f64::from(MAX_STEP_NUMBER)) as u8;
            let (x, y) = if let Some(r) = elem_screen {
                (r.x + 14.0, r.y + 14.0)
            } else if nums.len() >= 3 {
                frame_to_screen(nums[1], nums[2], map_ref).ok_or("bad_command: invalid step point")?
            } else {
                return Err("bad_command: step needs K X Y or K #N".into());
            };
            OverlayShape::StepBadge { step, x, y, label }
        }
        "label" | "card" | "text" | "answer" => {
            let text = label.unwrap_or_default();
            if text.is_empty() {
                return Ok(DrawCommand::NoOp);
            }
            let (x, y) = if let Some(r) = elem_screen {
                (r.x, (r.y - 34.0).max(map_ref.region[1] + 8.0))
            } else if nums.len() >= 2 {
                frame_to_screen(nums[0], nums[1], map_ref).ok_or("bad_command: invalid label point")?
            } else {
                (map_ref.region[0] + 32.0, map_ref.region[1] + 32.0)
            };
            OverlayShape::Label { x, y, text }
        }
        _ => return Ok(DrawCommand::NoOp),
    };

    let expires_ms = if keep { None } else { Some(now_ms + DEFAULT_TTL_MS) };
    Ok(DrawCommand::Add(OverlayItem {
        id: id.unwrap_or_else(|| format!("ov-{next_id}")),
        cmd_id: cmd_id.to_string(),
        shape,
        color,
        stroke_width,
        keep,
        created_ms: now_ms,
        expires_ms,
        clip_rect,
    }))
}

/// Thread-safe overlay scene state (manipulated from worker/events, rendered on overlay thread).
#[derive(Debug, Default)]
pub struct OverlayScene {
    pub enabled: bool,
    pub interactive: bool,
    pub items: VecDeque<OverlayItem>,
    pub cursor: Option<CursorCompanion>,
    pub confirm_anchor: Option<ConfirmAnchor>,
    pub next_id: u64,
}

impl OverlayScene {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            interactive: false,
            items: VecDeque::new(),
            cursor: None,
            confirm_anchor: None,
            next_id: 1,
        }
    }

    pub fn apply(&mut self, cmd: DrawCommand) -> Result<(), String> {
        match cmd {
            DrawCommand::Clear => {
                self.items.clear();
                self.cursor = None;
            }
            DrawCommand::EraseId(id) => {
                self.items.retain(|it| it.id != id);
            }
            DrawCommand::NoOp => {}
            DrawCommand::Add(item) => {
                // Replace same @id atomically.
                self.items.retain(|it| it.id != item.id);
                if item.keep {
                    let kept_count = self.items.iter().filter(|it| it.keep).count();
                    if kept_count >= MAX_KEPT_ITEMS {
                        return Err("draw_limit: maximum 8 kept drawings on screen".into());
                    }
                }
                while self.items.len() >= MAX_OVERLAY_ITEMS {
                    if let Some(pos) = self.items.iter().position(|it| !it.keep) {
                        self.items.remove(pos);
                    } else {
                        self.items.pop_front();
                    }
                }
                self.items.push_back(item);
            }
        }
        Ok(())
    }

    pub fn add_ripple(&mut self, x: f64, y: f64, color: [u8; 4], now_ms: u64, clip_rect: Option<OverlayRect>) {
        let id = format!("ripple-{}", self.next_id);
        self.next_id += 1;
        let _ = self.apply(DrawCommand::Add(OverlayItem {
            id,
            cmd_id: String::new(),
            shape: OverlayShape::Ripple {
                x,
                y,
                started_ms: now_ms,
                duration_ms: RIPPLE_DURATION_MS,
            },
            color,
            stroke_width: 3.0,
            keep: false,
            created_ms: now_ms,
            expires_ms: Some(now_ms + RIPPLE_DURATION_MS),
            clip_rect,
        }));
    }

    /// Remove expired items and return `true` if any active animation requires repaint ticks.
    pub fn prune(&mut self, now_ms: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|it| it.expires_ms.is_none_or(|exp| now_ms < exp));
        let has_ripple = self
            .items
            .iter()
            .any(|it| matches!(it.shape, OverlayShape::Ripple { .. }));
        has_ripple || self.items.len() != before
    }

    pub fn has_animation(&self) -> bool {
        self.items
            .iter()
            .any(|it| matches!(it.shape, OverlayShape::Ripple { .. }))
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.cursor.is_none() && self.confirm_anchor.is_none()
    }
}

/// Optional OS-native text renderer invoked by `OverlayCanvas` to draw crisp font glyphs.
pub trait TextBlitter {
    /// Measure `(width, height)` in pixels for `text` at `font_px`.
    fn measure(&mut self, text: &str, font_px: f64) -> (i32, i32);
    /// Render `text` into the premultiplied BGRA pixel buffer at top-left `(x, y)`.
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        pixels: &mut [u8],
        buf_w: i32,
        buf_h: i32,
        x: i32,
        y: i32,
        text: &str,
        font_px: f64,
        color: [u8; 4],
    );
}

/// Premultiplied-BGRA anti-aliased software canvas for one monitor window.
pub struct OverlayCanvas {
    pub width: i32,
    pub height: i32,
    pub origin_x: i32,
    pub origin_y: i32,
    pub scale: f64,
    pub pixels: Vec<u8>, // BGRA premultiplied
    clip: Option<(i32, i32, i32, i32)>,
}

impl OverlayCanvas {
    pub fn new(width: i32, height: i32, origin_x: i32, origin_y: i32, scale: f64) -> Self {
        let len = (width.max(1) as usize) * (height.max(1) as usize) * 4;
        Self {
            width: width.max(1),
            height: height.max(1),
            origin_x,
            origin_y,
            scale: if scale.is_finite() && scale > 0.0 { scale } else { 1.0 },
            pixels: vec![0u8; len],
            clip: None,
        }
    }

    pub fn clear(&mut self) {
        self.pixels.fill(0);
    }

    fn set_clip_global(&mut self, rect: Option<OverlayRect>) {
        self.clip = rect.map(|r| {
            let x0 = (r.x - f64::from(self.origin_x)).floor() as i32;
            let y0 = (r.y - f64::from(self.origin_y)).floor() as i32;
            let x1 = (r.right() - f64::from(self.origin_x)).ceil() as i32;
            let y1 = (r.bottom() - f64::from(self.origin_y)).ceil() as i32;
            (x0.max(0), y0.max(0), x1.min(self.width), y1.min(self.height))
        });
    }

    #[inline]
    fn blend_px(&mut self, x: i32, y: i32, rgba: [u8; 4], alpha_mul: f64) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        if let Some((cx0, cy0, cx1, cy1)) = self.clip
            && (x < cx0 || y < cy0 || x >= cx1 || y >= cy1)
        {
            return;
        }
        let sa = (f64::from(rgba[3]) / 255.0) * alpha_mul.clamp(0.0, 1.0);
        if sa <= 0.002 {
            return;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let sr = f64::from(rgba[0]) * sa;
        let sg = f64::from(rgba[1]) * sa;
        let sb = f64::from(rgba[2]) * sa;
        let inv = 1.0 - sa;
        self.pixels[idx] = (sb + f64::from(self.pixels[idx]) * inv).clamp(0.0, 255.0) as u8;
        self.pixels[idx + 1] = (sg + f64::from(self.pixels[idx + 1]) * inv).clamp(0.0, 255.0) as u8;
        self.pixels[idx + 2] = (sr + f64::from(self.pixels[idx + 2]) * inv).clamp(0.0, 255.0) as u8;
        self.pixels[idx + 3] = ((sa * 255.0) + f64::from(self.pixels[idx + 3]) * inv).clamp(0.0, 255.0) as u8;
    }

    fn lx(&self, gx: f64) -> f64 {
        gx - f64::from(self.origin_x)
    }

    fn ly(&self, gy: f64) -> f64 {
        gy - f64::from(self.origin_y)
    }

    pub fn draw_disc(&mut self, cx: f64, cy: f64, r: f64, color: [u8; 4], alpha_mul: f64) {
        let x0 = (cx - r - 1.5).floor() as i32;
        let y0 = (cy - r - 1.5).floor() as i32;
        let x1 = (cx + r + 1.5).ceil() as i32;
        let y1 = (cy + r + 1.5).ceil() as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = ((f64::from(x) - cx).powi(2) + (f64::from(y) - cy).powi(2)).sqrt();
                let cov = (r + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(x, y, color, cov * alpha_mul);
                }
            }
        }
    }

    pub fn draw_ring(&mut self, cx: f64, cy: f64, r: f64, stroke: f64, color: [u8; 4], alpha_mul: f64) {
        let half = stroke * 0.5;
        let pad = half + 2.0;
        let x0 = (cx - r - pad).floor() as i32;
        let y0 = (cy - r - pad).floor() as i32;
        let x1 = (cx + r + pad).ceil() as i32;
        let y1 = (cy + r + pad).ceil() as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = ((f64::from(x) - cx).powi(2) + (f64::from(y) - cy).powi(2)).sqrt();
                let dist = (d - r).abs();
                let cov = (half + 0.7 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(x, y, color, cov * alpha_mul);
                }
            }
        }
    }

    pub fn draw_ellipse(&mut self, x: f64, y: f64, w: f64, h: f64, stroke: f64, color: [u8; 4]) {
        let rx = (w * 0.5).max(4.0);
        let ry = (h * 0.5).max(4.0);
        let cx = x + rx;
        let cy = y + ry;
        let steps = ((rx + ry) * 2.5).clamp(64.0, 480.0) as usize;
        let mut prev = (cx + rx, cy);
        for i in 1..=steps {
            let a = std::f64::consts::TAU * (i as f64) / (steps as f64);
            let cur = (cx + rx * a.cos(), cy + ry * a.sin());
            self.draw_segment(prev.0, prev.1, cur.0, cur.1, stroke, color, 1.0);
            prev = cur;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_segment(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, stroke: f64, color: [u8; 4], alpha_mul: f64) {
        let dx = x2 - x1;
        let dy = y2 - y1;
        let len2 = dx * dx + dy * dy;
        let half = stroke * 0.5;
        let pad = half + 2.0;
        let x0 = (x1.min(x2) - pad).floor() as i32;
        let y0 = (y1.min(y2) - pad).floor() as i32;
        let mx = (x1.max(x2) + pad).ceil() as i32;
        let my = (y1.max(y2) + pad).ceil() as i32;
        for y in y0..=my {
            for x in x0..=mx {
                let px = f64::from(x);
                let py = f64::from(y);
                let t = if len2 > 1e-6 {
                    (((px - x1) * dx + (py - y1) * dy) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let d = ((px - (x1 + t * dx)).powi(2) + (py - (y1 + t * dy)).powi(2)).sqrt();
                let cov = (half + 0.7 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(x, y, color, cov * alpha_mul);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_rounded_rect(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        radius: f64,
        fill: Option<[u8; 4]>,
        border: Option<([u8; 4], f64)>,
    ) {
        let hw = (w * 0.5).max(1.0);
        let hh = (h * 0.5).max(1.0);
        let r = radius.clamp(0.0, hw.min(hh));
        let cx = x + hw;
        let cy = y + hh;
        let pad = border.map_or(2.0, |(_, s)| s + 3.0);
        let x0 = (x - pad).floor() as i32;
        let y0 = (y - pad).floor() as i32;
        let x1 = (x + w + pad).ceil() as i32;
        let y1 = (y + h + pad).ceil() as i32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let qx = (f64::from(px) - cx).abs() - (hw - r);
                let qy = (f64::from(py) - cy).abs() - (hh - r);
                let out = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
                let inside = qx.max(qy).min(0.0);
                let sdf = out + inside - r;
                if let Some(fc) = fill {
                    let fcov = (0.5 - sdf).clamp(0.0, 1.0);
                    if fcov > 0.0 {
                        self.blend_px(px, py, fc, fcov);
                    }
                }
                if let Some((bc, bw)) = border {
                    let half = bw * 0.5;
                    let bcov = (half + 0.7 - sdf.abs()).clamp(0.0, 1.0);
                    if bcov > 0.0 {
                        self.blend_px(px, py, bc, bcov);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_arrow(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, straight: bool, stroke: f64, color: [u8; 4]) {
        let dx = x2 - x1;
        let dy = y2 - y1;
        let dist = (dx * dx + dy * dy).sqrt().max(1.0);
        let (tx, ty) = if straight || dist < 40.0 {
            self.draw_segment(x1, y1, x2, y2, stroke + 4.0, color, 0.22);
            self.draw_segment(x1, y1, x2, y2, stroke, color, 1.0);
            (dx / dist, dy / dist)
        } else {
            let nx = -dy / dist;
            let ny = dx / dist;
            let bend = (dist * 0.16).clamp(12.0, 48.0);
            let cx = (x1 + x2) * 0.5 + nx * bend;
            let cy = (y1 + y2) * 0.5 + ny * bend;
            let segs = 28usize;
            let mut prev = (x1, y1);
            for i in 1..=segs {
                let t = (i as f64) / (segs as f64);
                let inv = 1.0 - t;
                let cur = (
                    inv * inv * x1 + 2.0 * inv * t * cx + t * t * x2,
                    inv * inv * y1 + 2.0 * inv * t * cy + t * t * y2,
                );
                self.draw_segment(prev.0, prev.1, cur.0, cur.1, stroke + 4.0, color, 0.20);
                self.draw_segment(prev.0, prev.1, cur.0, cur.1, stroke, color, 1.0);
                prev = cur;
            }
            let end_dx = x2 - cx;
            let end_dy = y2 - cy;
            let elen = (end_dx * end_dx + end_dy * end_dy).sqrt().max(1.0);
            (end_dx / elen, end_dy / elen)
        };
        let head_len = dip_to_px(13.0, self.scale).max(stroke * 3.0);
        let head_w = head_len * 0.58;
        let bx = x2 - tx * head_len;
        let by = y2 - ty * head_len;
        let px = -ty;
        let py = tx;
        let p1 = (bx + px * head_w, by + py * head_w);
        let p2 = (bx - px * head_w, by - py * head_w);
        self.draw_segment(x2, y2, p1.0, p1.1, stroke.max(2.6), color, 1.0);
        self.draw_segment(x2, y2, p2.0, p2.1, stroke.max(2.6), color, 1.0);
        self.draw_segment(p1.0, p1.1, p2.0, p2.1, stroke.max(2.2), color, 0.85);
    }

    pub fn draw_cursor_companion(&mut self, cx: f64, cy: f64, color: [u8; 4]) {
        // Soft Canopy glow + sleek directional pointer arrow.
        let s = self.scale;
        self.draw_disc(cx + 4.0 * s, cy + 4.0 * s, 14.0 * s, color, 0.22);
        let tip = (cx, cy);
        let left = (cx + 1.5 * s, cy + 19.0 * s);
        let notch = (cx + 6.5 * s, cy + 14.0 * s);
        let right = (cx + 14.5 * s, cy + 13.5 * s);
        let outline = [0x0C, 0x0D, 0x10, 0xFF];
        for (a, b) in [(tip, left), (left, notch), (notch, right), (right, tip)] {
            self.draw_segment(a.0, a.1, b.0, b.1, 4.4 * s, outline, 0.85);
        }
        // Fill triangle halves for crisp pointer silhouette.
        for (a, b) in [(tip, left), (left, notch), (notch, right), (right, tip)] {
            self.draw_segment(a.0, a.1, b.0, b.1, 2.2 * s, color, 1.0);
        }
        self.draw_disc(cx + 5.5 * s, cy + 9.5 * s, 4.0 * s, color, 0.95);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pill_label(
        &mut self,
        gx: f64,
        gy: f64,
        text: &str,
        border_color: [u8; 4],
        blitter: &mut Option<&mut dyn TextBlitter>,
    ) {
        let font_px = dip_to_px(12.5, self.scale);
        let pad_x = dip_to_px(9.0, self.scale);
        let pad_y = dip_to_px(4.5, self.scale);
        let (tw, th) = if let Some(b) = blitter.as_deref_mut() {
            let (mw, mh) = b.measure(text, font_px);
            let pw = (f64::from(mw) + pad_x * 2.0).max(dip_to_px(32.0, self.scale));
            let ph = (f64::from(mh) + pad_y * 2.0).max(dip_to_px(22.0, self.scale));
            let lx = self.lx(gx).clamp(4.0, (f64::from(self.width) - pw - 4.0).max(4.0));
            let ly = self.ly(gy).clamp(4.0, (f64::from(self.height) - ph - 4.0).max(4.0));
            self.draw_rounded_rect(
                lx,
                ly,
                pw,
                ph,
                ph * 0.42,
                Some(COLOR_OBSIDIAN_BG),
                Some((border_color, 1.4)),
            );
            b.draw(
                &mut self.pixels,
                self.width,
                self.height,
                (lx + pad_x).round() as i32,
                (ly + pad_y).round() as i32,
                text,
                font_px,
                COLOR_TEXT_WHITE,
            );
            return;
        } else {
            (
                (text.chars().count() as f64 * font_px * 0.56) as i32,
                (font_px * 1.3) as i32,
            )
        };
        let pw = (f64::from(tw) + pad_x * 2.0).max(dip_to_px(32.0, self.scale));
        let ph = (f64::from(th) + pad_y * 2.0).max(dip_to_px(22.0, self.scale));
        let lx = self.lx(gx).clamp(4.0, (f64::from(self.width) - pw - 4.0).max(4.0));
        let ly = self.ly(gy).clamp(4.0, (f64::from(self.height) - ph - 4.0).max(4.0));
        self.draw_rounded_rect(
            lx,
            ly,
            pw,
            ph,
            ph * 0.42,
            Some(COLOR_OBSIDIAN_BG),
            Some((border_color, 1.4)),
        );
    }

    /// Render the full `OverlayScene` into this monitor's premultiplied BGRA buffer.
    pub fn render(&mut self, scene: &OverlayScene, now_ms: u64, mut blitter: Option<&mut dyn TextBlitter>) {
        self.clear();
        if !scene.enabled {
            return;
        }
        let s = self.scale;
        for item in &scene.items {
            self.set_clip_global(item.clip_rect);
            let sw = dip_to_px(item.stroke_width, s).max(1.5);
            match &item.shape {
                OverlayShape::Point { x, y, label } => {
                    let (lx, ly) = (self.lx(*x), self.ly(*y));
                    self.draw_disc(lx, ly, 16.0 * s, item.color, 0.20);
                    self.draw_ring(lx, ly, 10.5 * s, 2.2 * s, item.color, 0.95);
                    self.draw_disc(lx, ly, 4.0 * s, item.color, 1.0);
                    if let Some(text) = label {
                        self.draw_pill_label(*x + 16.0 * s, *y - 12.0 * s, text, item.color, &mut blitter);
                    }
                }
                OverlayShape::Circle { x, y, r, label } => {
                    let (lx, ly) = (self.lx(*x), self.ly(*y));
                    self.draw_ring(lx, ly, *r, sw + 4.0 * s, item.color, 0.22);
                    self.draw_ring(lx, ly, *r, sw, item.color, 0.96);
                    if let Some(text) = label {
                        self.draw_pill_label(*x + *r + 8.0 * s, *y - 12.0 * s, text, item.color, &mut blitter);
                    }
                }
                OverlayShape::Ellipse { x, y, w, h, label } => {
                    self.draw_ellipse(self.lx(*x), self.ly(*y), *w, *h, sw, item.color);
                    if let Some(text) = label {
                        self.draw_pill_label(*x, *y - 28.0 * s, text, item.color, &mut blitter);
                    }
                }
                OverlayShape::Highlight { x, y, w, h, label } => {
                    let fill = [item.color[0], item.color[1], item.color[2], 0x26];
                    self.draw_rounded_rect(
                        self.lx(*x),
                        self.ly(*y),
                        *w,
                        *h,
                        8.0 * s,
                        Some(fill),
                        Some((item.color, sw)),
                    );
                    if let Some(text) = label {
                        self.draw_pill_label(*x, *y - 28.0 * s, text, item.color, &mut blitter);
                    }
                }
                OverlayShape::Line { x1, y1, x2, y2 } => {
                    self.draw_segment(
                        self.lx(*x1),
                        self.ly(*y1),
                        self.lx(*x2),
                        self.ly(*y2),
                        sw,
                        item.color,
                        0.95,
                    );
                }
                OverlayShape::Arrow {
                    x1,
                    y1,
                    x2,
                    y2,
                    straight,
                    label,
                } => {
                    self.draw_arrow(
                        self.lx(*x1),
                        self.ly(*y1),
                        self.lx(*x2),
                        self.ly(*y2),
                        *straight,
                        sw,
                        item.color,
                    );
                    if let Some(text) = label {
                        self.draw_pill_label(*x1, *y1 - 26.0 * s, text, item.color, &mut blitter);
                    }
                }
                OverlayShape::StepBadge { step, x, y, label } => {
                    let (lx, ly) = (self.lx(*x), self.ly(*y));
                    let r = 13.5 * s;
                    self.draw_disc(lx, ly + 2.0 * s, r + 2.5 * s, [0, 0, 0, 0x99], 0.55);
                    self.draw_disc(lx, ly, r, item.color, 1.0);
                    self.draw_ring(lx, ly, r, 1.5 * s, COLOR_OBSIDIAN_BG, 0.9);
                    let num = step.to_string();
                    if let Some(b) = blitter.as_deref_mut() {
                        let font_px = dip_to_px(13.0, s);
                        let (tw, th) = b.measure(&num, font_px);
                        b.draw(
                            &mut self.pixels,
                            self.width,
                            self.height,
                            (lx - f64::from(tw) * 0.5).round() as i32,
                            (ly - f64::from(th) * 0.5).round() as i32,
                            &num,
                            font_px,
                            COLOR_OBSIDIAN_BG,
                        );
                    }
                    if let Some(text) = label {
                        self.draw_pill_label(*x + r + 8.0 * s, *y - 12.0 * s, text, item.color, &mut blitter);
                    }
                }
                OverlayShape::Label { x, y, text } => {
                    self.draw_pill_label(*x, *y, text, item.color, &mut blitter);
                }
                OverlayShape::Ripple {
                    x,
                    y,
                    started_ms,
                    duration_ms,
                } => {
                    let elapsed = now_ms.saturating_sub(*started_ms) as f64;
                    let t = (elapsed / (*duration_ms).max(1) as f64).clamp(0.0, 1.0);
                    let ease = 1.0 - (1.0 - t).powi(3);
                    let radius = (8.0 + 34.0 * ease) * s;
                    let alpha = (1.0 - t) * 0.92;
                    let (lx, ly) = (self.lx(*x), self.ly(*y));
                    self.draw_ring(lx, ly, radius, 2.8 * s, item.color, alpha);
                    if t < 0.55 {
                        self.draw_disc(lx, ly, 5.0 * s * (1.0 - t), item.color, alpha * 0.65);
                    }
                }
            }
        }

        if let Some(anchor) = &scene.confirm_anchor {
            self.set_clip_global(anchor.clip_rect);
            let (lx, ly) = (self.lx(anchor.x), self.ly(anchor.y));
            self.draw_disc(lx, ly, 26.0 * s, COLOR_AMBER, 0.20);
            self.draw_ring(lx, ly, 22.0 * s, 3.0 * s, COLOR_AMBER, 0.98);
            self.draw_disc(lx, ly, 4.5 * s, COLOR_AMBER, 1.0);
            let msg = format!("Confirm: {}", anchor.summary.chars().take(68).collect::<String>());
            self.draw_pill_label(
                anchor.x + 28.0 * s,
                anchor.y - 14.0 * s,
                &msg,
                COLOR_AMBER,
                &mut blitter,
            );
        }

        if let Some(cursor) = &scene.cursor {
            self.set_clip_global(cursor.clip_rect);
            self.draw_cursor_companion(self.lx(cursor.x), self.ly(cursor.y), cursor.color);
            if let Some(text) = &cursor.label {
                self.draw_pill_label(
                    cursor.x + 18.0 * s,
                    cursor.y + 18.0 * s,
                    text,
                    cursor.color,
                    &mut blitter,
                );
            }
        }

        self.set_clip_global(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_mapping() -> Mapping {
        Mapping {
            region: [-1920.0, 0.0, 1920.0, 1080.0],
            frame: [1280, 720],
        }
    }

    #[test]
    fn multi_monitor_and_dpi_coordinate_conversion() {
        let m = sample_mapping();
        // Left secondary monitor origin maps cleanly (negative X).
        let (gx, gy) = frame_to_screen(0.0, 0.0, &m).unwrap();
        assert_eq!((gx, gy), (-1920.0, 0.0));
        let (cx, cy) = frame_to_screen(640.0, 360.0, &m).unwrap();
        assert_eq!((cx, cy), (-960.0, 540.0));
        assert_eq!(dip_to_px(10.0, 1.5), 15.0);

        let monitors = vec![
            OverlayMonitor {
                id: 1,
                left: 0,
                top: 0,
                width: 2560,
                height: 1440,
                dpi: 144,
                scale: 1.5,
                is_primary: true,
            },
            OverlayMonitor {
                id: 2,
                left: -1920,
                top: 0,
                width: 1920,
                height: 1080,
                dpi: 96,
                scale: 1.0,
                is_primary: false,
            },
        ];
        assert_eq!(monitor_for_point(&monitors, -500.0, 300.0).unwrap().id, 2);
        assert_eq!(monitor_for_point(&monitors, 100.0, 100.0).unwrap().id, 1);
    }

    #[test]
    fn parses_all_guide_draw_primitives_and_options() {
        let m = Mapping {
            region: [0.0, 0.0, 1280.0, 720.0],
            frame: [1280, 720],
        };
        let p = parse_draw_line(
            "1",
            r#"point 100 200 "Click here" color=orange"#,
            Some(&m),
            None,
            None,
            10,
            1,
        )
        .unwrap();
        assert!(
            matches!(p, DrawCommand::Add(it) if matches!(it.shape, OverlayShape::Point { x, y, .. } if x == 100.0 && y == 200.0))
        );

        let c = parse_draw_line(
            "2",
            r#"circle 300 400 25 color=#34D399 @c1 keep"#,
            Some(&m),
            None,
            None,
            10,
            2,
        )
        .unwrap();
        assert!(
            matches!(c, DrawCommand::Add(it) if it.id == "c1" && it.keep && matches!(it.shape, OverlayShape::Circle { r: 25.0, .. }))
        );

        let a = parse_draw_line(
            "3",
            r#"arrow 50 60 250 180 straight "Next""#,
            Some(&m),
            None,
            None,
            10,
            3,
        )
        .unwrap();
        assert!(matches!(a, DrawCommand::Add(it) if matches!(it.shape, OverlayShape::Arrow { straight: true, .. })));

        let h = parse_draw_line("4", r#"highlight 10 20 100 50 "Target""#, Some(&m), None, None, 10, 4).unwrap();
        assert!(
            matches!(h, DrawCommand::Add(it) if matches!(it.shape, OverlayShape::Highlight { w: 100.0, h: 50.0, .. }))
        );

        let s = parse_draw_line("5", r#"step 3 120 140 "Save file""#, Some(&m), None, None, 10, 5).unwrap();
        assert!(matches!(s, DrawCommand::Add(it) if matches!(it.shape, OverlayShape::StepBadge { step: 3, .. })));

        let er = parse_draw_line("6", "erase @c1", Some(&m), None, None, 10, 6).unwrap();
        assert_eq!(er, DrawCommand::EraseId("c1".into()));

        let cl = parse_draw_line("7", "clear", Some(&m), None, None, 10, 7).unwrap();
        assert_eq!(cl, DrawCommand::Clear);
    }

    #[test]
    fn enforces_kept_limit_id_replacement_and_clearing() {
        let mut scene = OverlayScene::new(true);
        let m = Mapping {
            region: [0.0, 0.0, 800.0, 600.0],
            frame: [800, 600],
        };
        for i in 0..MAX_KEPT_ITEMS {
            let cmd = parse_draw_line(
                &i.to_string(),
                &format!("point 10 10 @k{i} keep"),
                Some(&m),
                None,
                None,
                0,
                i as u64,
            )
            .unwrap();
            scene.apply(cmd).unwrap();
        }
        // Exceeding 8 kept items returns draw_limit.
        let extra = parse_draw_line("x", "point 10 10 @overflow keep", Some(&m), None, None, 0, 99).unwrap();
        assert!(scene.apply(extra).unwrap_err().starts_with("draw_limit"));
        // Replacing existing @id succeeds.
        let replace = parse_draw_line("r", "point 20 20 @k0 keep", Some(&m), None, None, 0, 100).unwrap();
        scene.apply(replace).unwrap();
        assert_eq!(scene.items.len(), MAX_KEPT_ITEMS);
        // Clear removes everything including cursor.
        scene.cursor = Some(CursorCompanion {
            x: 50.0,
            y: 50.0,
            label: None,
            color: COLOR_CANOPY,
            clip_rect: None,
        });
        scene.apply(DrawCommand::Clear).unwrap();
        assert!(scene.is_empty());
    }

    #[test]
    fn renders_transparent_canvas_primitives_and_respects_private_clip() {
        let mut canvas = OverlayCanvas::new(320, 220, 0, 0, 1.0);
        let mut scene = OverlayScene::new(true);
        let clip = OverlayRect {
            x: 0.0,
            y: 0.0,
            w: 160.0,
            h: 220.0,
        };
        scene.items.push_back(OverlayItem {
            id: "h1".into(),
            cmd_id: "1".into(),
            shape: OverlayShape::Highlight {
                x: 40.0,
                y: 40.0,
                w: 200.0, // intentionally crosses clip boundary at x=160
                h: 80.0,
                label: None,
            },
            color: COLOR_CANOPY,
            stroke_width: 3.0,
            keep: true,
            created_ms: 0,
            expires_ms: None,
            clip_rect: Some(clip),
        });
        canvas.render(&scene, 0, None);
        // Inside clip: non-transparent pixel on highlight border.
        let inside_idx = (40 * 320 + 80) * 4 + 3;
        assert!(
            canvas.pixels[inside_idx] > 0,
            "expected visible border inside Private App clip"
        );
        // Outside clip (x=200): MUST remain fully transparent (alpha == 0).
        let outside_idx = (40 * 320 + 200) * 4 + 3;
        assert_eq!(
            canvas.pixels[outside_idx], 0,
            "Private App clip must prevent bleed outside target rect"
        );
        // Empty corner: remains transparent.
        assert_eq!(canvas.pixels[3], 0);
    }

    #[test]
    fn renders_all_primitives_ripple_cursor_and_confirm_anchor() {
        let mut canvas = OverlayCanvas::new(400, 300, 0, 0, 1.0);
        let mut scene = OverlayScene::new(true);
        scene.items.push_back(OverlayItem {
            id: "pt".into(),
            cmd_id: "1".into(),
            shape: OverlayShape::Point {
                x: 40.0,
                y: 40.0,
                label: Some("Start".into()),
            },
            color: COLOR_CANOPY,
            stroke_width: 3.0,
            keep: true,
            created_ms: 0,
            expires_ms: None,
            clip_rect: None,
        });
        scene.items.push_back(OverlayItem {
            id: "st".into(),
            cmd_id: "2".into(),
            shape: OverlayShape::StepBadge {
                step: 2,
                x: 120.0,
                y: 60.0,
                label: Some("Click".into()),
            },
            color: COLOR_CANOPY,
            stroke_width: 3.0,
            keep: true,
            created_ms: 0,
            expires_ms: None,
            clip_rect: None,
        });
        scene.items.push_back(OverlayItem {
            id: "ar".into(),
            cmd_id: "3".into(),
            shape: OverlayShape::Arrow {
                x1: 50.0,
                y1: 120.0,
                x2: 180.0,
                y2: 180.0,
                straight: false,
                label: None,
            },
            color: COLOR_CANOPY,
            stroke_width: 3.0,
            keep: true,
            created_ms: 0,
            expires_ms: None,
            clip_rect: None,
        });
        scene.add_ripple(250.0, 200.0, COLOR_CANOPY, 0, None);
        scene.cursor = Some(CursorCompanion {
            x: 300.0,
            y: 80.0,
            label: None,
            color: COLOR_CANOPY,
            clip_rect: None,
        });
        scene.confirm_anchor = Some(ConfirmAnchor {
            confirm_id: "cf1".into(),
            x: 200.0,
            y: 240.0,
            summary: "click Save".into(),
            clip_rect: None,
        });
        canvas.render(&scene, 120, None);
        let non_zero = canvas.pixels.chunks_exact(4).filter(|p| p[3] > 0).count();
        assert!(non_zero > 500, "expected rich overlay pixels, got {non_zero}");
        // Pruning past ripple duration removes the ripple and stops animation ticks.
        assert!(scene.has_animation());
        scene.prune(RIPPLE_DURATION_MS + 10);
        assert!(!scene.has_animation());
    }
}
