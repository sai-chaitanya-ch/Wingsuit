//! OS-neutral types, query matching, and privacy redaction guards for local
//! on-device OCR (`Windows.Media.Ocr` on Windows).
//!
//! Zero cloud egress: OCR runs strictly on local frames after password-field
//! blackout and Private App isolation.

use serde::{Deserialize, Serialize};
use wingsuit_client_core::privacy::{AxNode, TargetBinding};
use wingsuit_client_core::protocol::AxElement;

/// Maximum pixels on a single axis accepted by the local OCR wrapper.
pub const MAX_OCR_DIMENSION: u32 = 8192;

/// Maximum total pixel count accepted by the local OCR wrapper.
pub const MAX_OCR_PIXELS: u64 = 16_000_000;

/// Default TTL for reusing a cached OCR result on an unchanged frame.
pub const DEFAULT_OCR_CACHE_TTL_MS: u64 = 5_000;

/// Minimum interval between proactive local OCR refreshes during Live screen observation.
pub const LIVE_OCR_MIN_INTERVAL_MS: u64 = 2_000;

/// Maximum OCR-derived fallback nodes appended when UIA is sparse.
/// High enough to cover dense document/PDF pages (toolbar + table + body text)
/// without dropping lower-page headings like "COURSE DESCRIPTION:".
pub const MAX_OCR_ELEMENTS: usize = 250;

/// Maximum words merged into one OCR element box so centers stay tight on the target word.
const MAX_PHRASE_WORDS: usize = 3;

/// Maximum characters merged into one OCR element box.
const MAX_PHRASE_CHARS: usize = 32;

/// Maximum characters included in compact Live OCR context previews.
pub const MAX_OCR_CONTEXT_CHARS: usize = 420;

/// Minimum named UIA elements before skipping OCR fallback altogether.
const MIN_RICH_UIA_ELEMENTS: usize = 3;

const INTERACTIVE_ROLES: &[&str] = &[
    "button", "field", "link", "tab", "menuitem", "cell", "row", "checkbox", "radio", "combobox", "slider",
];

/// Single recognized word with pixel bounds in the OCR frame coordinate space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrWordItem {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl OcrWordItem {
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn intersects(&self, rect: [f64; 4]) -> bool {
        let rx2 = rect[0] + rect[2];
        let ry2 = rect[1] + rect[3];
        let wx2 = self.x + self.w;
        let wy2 = self.y + self.h;
        self.x < rx2 && wx2 > rect[0] && self.y < ry2 && wy2 > rect[1]
    }
}

/// Ranked match returned when searching OCR words for a UI label or phrase.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrMatch {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub cx: f64,
    pub cy: f64,
    pub score: f64,
}

/// Result returned by a local OCR scan.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OcrReport {
    pub language: String,
    pub words: Vec<OcrWordItem>,
    pub text: String,
    pub warning: Option<String>,
}

/// Installed OCR recognizer language metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrLanguageInfo {
    pub tag: String,
    pub display_name: String,
}

/// Validate image dimensions and buffer length before passing pixels to WinRT.
pub fn validate_bgra_input(width: u32, height: u32, byte_len: usize) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("OCR image is empty.".into());
    }
    if width > MAX_OCR_DIMENSION || height > MAX_OCR_DIMENSION {
        return Err(format!(
            "OCR image exceeds max dimension ({width}x{height} > {MAX_OCR_DIMENSION})."
        ));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_OCR_PIXELS {
        return Err(format!(
            "OCR image exceeds max pixel budget ({pixels} > {MAX_OCR_PIXELS})."
        ));
    }
    let expected = (pixels as usize)
        .checked_mul(4)
        .ok_or("OCR image byte size overflow.")?;
    if byte_len != expected {
        return Err(format!(
            "OCR buffer size mismatch: got {byte_len} bytes, expected {expected}."
        ));
    }
    Ok(())
}

/// Normalize OCR search queries (lowercase, collapsed whitespace, trimmed punctuation).
pub fn normalize_ocr_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = true;
    for ch in s.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_alphanumeric() || lower == '-' || lower == '_' {
            out.push(lower);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

/// Defense-in-depth: drop any recognized word that overlaps a masked/password rect.
pub fn filter_redacted_rects(words: Vec<OcrWordItem>, masked_rects: &[[f64; 4]]) -> Vec<OcrWordItem> {
    if masked_rects.is_empty() {
        return words;
    }
    words
        .into_iter()
        .filter(|w| !masked_rects.iter().any(|r| w.intersects(*r)))
        .collect()
}

/// Choose the requested language tag if installed, or fall back honestly with a warning.
pub fn select_ocr_language(
    available: &[OcrLanguageInfo],
    requested: &str,
) -> Result<(Option<OcrLanguageInfo>, Option<String>), String> {
    if available.is_empty() {
        return Err(
            "No Windows OCR language packs are installed on this PC. Install one under Windows Settings > Time & language > Language & region."
                .into(),
        );
    }
    let req = requested.trim();
    if req.is_empty() || req.eq_ignore_ascii_case("auto") {
        return Ok((None, None));
    }
    let req_low = req.to_ascii_lowercase();
    if let Some(exact) = available.iter().find(|l| l.tag.eq_ignore_ascii_case(req)) {
        return Ok((Some(exact.clone()), None));
    }
    let req_primary = req_low.split(['-', '_']).next().unwrap_or(&req_low);
    if let Some(prefix) = available.iter().find(|l| {
        let t = l.tag.to_ascii_lowercase();
        t.split(['-', '_']).next().unwrap_or(&t) == req_primary
    }) {
        return Ok((
            Some(prefix.clone()),
            Some(format!(
                "Requested OCR language '{req}' is not installed; using '{}' ({}).",
                prefix.display_name, prefix.tag
            )),
        ));
    }
    let fallback = available[0].clone();
    Ok((
        Some(fallback.clone()),
        Some(format!(
            "OCR language '{req}' is not installed on this PC; falling back to '{}' ({}).",
            fallback.display_name, fallback.tag
        )),
    ))
}

/// Search OCR words for an exact word, substring, or contiguous multi-word phrase.
pub fn find_text_matches(words: &[OcrWordItem], query: &str, limit: usize) -> Vec<OcrMatch> {
    let norm_q = normalize_ocr_query(query);
    if norm_q.is_empty() || limit == 0 || words.is_empty() {
        return Vec::new();
    }
    let q_tokens: Vec<&str> = norm_q.split_whitespace().collect();
    let mut matches: Vec<OcrMatch> = Vec::new();

    if q_tokens.len() == 1 {
        let tok = q_tokens[0];
        for w in words {
            let nw = normalize_ocr_query(&w.text);
            if nw.is_empty() {
                continue;
            }
            let score = if nw == tok {
                1.0
            } else if nw.starts_with(tok) {
                0.85
            } else if nw.contains(tok) {
                0.70
            } else {
                continue;
            };
            let (cx, cy) = w.center();
            matches.push(OcrMatch {
                text: w.text.clone(),
                x: w.x,
                y: w.y,
                w: w.w,
                h: w.h,
                cx,
                cy,
                score,
            });
        }
    } else {
        let win = q_tokens.len();
        if words.len() >= win {
            for slice in words.windows(win) {
                // Only join tokens on roughly the same horizontal baseline.
                let first_cy = slice[0].center().1;
                let same_line = slice
                    .iter()
                    .all(|w| (w.center().1 - first_cy).abs() <= w.h.max(12.0) * 1.2);
                if !same_line {
                    continue;
                }
                let joined_raw: String = slice.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
                let joined_norm = normalize_ocr_query(&joined_raw);
                let score = if joined_norm == norm_q {
                    1.0
                } else {
                    let hits = q_tokens
                        .iter()
                        .zip(slice.iter())
                        .filter(|(qt, w)| normalize_ocr_query(&w.text) == **qt)
                        .count();
                    if hits == win {
                        0.98
                    } else if joined_norm.contains(&norm_q) {
                        0.80
                    } else if hits >= win.saturating_sub(1) && win >= 3 {
                        0.65
                    } else {
                        continue;
                    }
                };
                let x1 = slice.iter().map(|w| w.x).fold(f64::INFINITY, f64::min);
                let y1 = slice.iter().map(|w| w.y).fold(f64::INFINITY, f64::min);
                let x2 = slice.iter().map(|w| w.x + w.w).fold(f64::NEG_INFINITY, f64::max);
                let y2 = slice.iter().map(|w| w.y + w.h).fold(f64::NEG_INFINITY, f64::max);
                let w = (x2 - x1).max(0.0);
                let h = (y2 - y1).max(0.0);
                matches.push(OcrMatch {
                    text: joined_raw,
                    x: x1,
                    y: y1,
                    w,
                    h,
                    cx: x1 + w / 2.0,
                    cy: y1 + h / 2.0,
                    score,
                });
            }
        }
        // Fallback: individual strong token matches if no phrase window hit.
        if matches.is_empty() {
            for w in words {
                let nw = normalize_ocr_query(&w.text);
                if q_tokens.iter().any(|qt| *qt == nw && qt.len() >= 3) {
                    let (cx, cy) = w.center();
                    matches.push(OcrMatch {
                        text: w.text.clone(),
                        x: w.x,
                        y: w.y,
                        w: w.w,
                        h: w.h,
                        cx,
                        cy,
                        score: 0.55,
                    });
                }
            }
        }
    }

    matches.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
    });
    matches.truncate(limit);
    matches
}

/// Build a compact single-string preview without exceeding `max_chars`.
pub fn truncate_preview(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Fast deterministic FNV-1a fingerprint sampled across a JPEG/BGRA buffer so
/// unchanged frames reuse cached OCR results without running full recognition again.
pub fn frame_fingerprint(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, b: u8| {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x0100_0000_01b3);
    };
    for b in (bytes.len() as u64).to_le_bytes() {
        mix(&mut hash, b);
    }
    let step = (bytes.len() / 2048).max(1);
    let mut i = 0;
    while i < bytes.len() {
        mix(&mut hash, bytes[i]);
        i += step;
    }
    if let Some(&last) = bytes.last() {
        mix(&mut hash, last);
    }
    hash
}

/// Single-slot TTL cache keyed by capture scope and frame fingerprint.
#[derive(Debug, Default)]
pub struct OcrCache {
    scope_key: String,
    hash: u64,
    created_at_ms: u64,
    report: Option<OcrReport>,
}

impl OcrCache {
    pub fn get_if_fresh(&self, scope_key: &str, hash: u64, now_ms: u64, ttl_ms: u64) -> Option<&OcrReport> {
        let report = self.report.as_ref()?;
        if self.scope_key == scope_key && self.hash == hash && now_ms.saturating_sub(self.created_at_ms) <= ttl_ms {
            Some(report)
        } else {
            None
        }
    }

    pub fn put(&mut self, scope_key: String, hash: u64, now_ms: u64, report: OcrReport) {
        self.scope_key = scope_key;
        self.hash = hash;
        self.created_at_ms = now_ms;
        self.report = Some(report);
    }

    pub fn clear(&mut self) {
        self.scope_key.clear();
        self.hash = 0;
        self.created_at_ms = 0;
        self.report = None;
    }
}

fn node_has_name(n: &AxNode) -> bool {
    n.title.as_deref().is_some_and(|s| !s.trim().is_empty())
        || n.label.as_deref().is_some_and(|s| !s.trim().is_empty())
        || n.placeholder.as_deref().is_some_and(|s| !s.trim().is_empty())
}

/// Collect visible, non-secure UIA nodes belonging strictly to `target`.
pub fn collect_target_ax_info(roots: &[AxNode], target: TargetBinding) -> (usize, usize, Vec<[i64; 4]>) {
    let mut named_interactive = 0usize;
    let mut named_total = 0usize;
    let mut rects = Vec::new();
    let mut stack: Vec<&AxNode> = roots.iter().collect();
    while let Some(n) = stack.pop() {
        if n.secure || n.owner != Some(target) {
            continue;
        }
        let is_ocr = n.id.as_deref().is_some_and(|id| id.starts_with("ocr:"));
        if !is_ocr && node_has_name(n) && n.rect[2] > 0 && n.rect[3] > 0 {
            named_total += 1;
            if INTERACTIVE_ROLES.contains(&n.role.as_str()) {
                named_interactive += 1;
            }
            rects.push(n.rect);
        }
        for c in &n.children {
            stack.push(c);
        }
    }
    (named_interactive, named_total, rects)
}

/// Accessibility-first gate: run OCR fallback ONLY when UIA provides insufficient
/// named controls (e.g., canvas/Electron/custom-drawn/image-based UI).
pub fn should_run_ocr_fallback(roots: &[AxNode], target: TargetBinding) -> bool {
    let (named_interactive, named_total, _) = collect_target_ax_info(roots, target);
    named_interactive == 0 && named_total < MIN_RICH_UIA_ELEMENTS
}

fn rect_contains_point(rect: [i64; 4], x: f64, y: f64) -> bool {
    rect[2] > 0
        && rect[3] > 0
        && x >= rect[0] as f64
        && y >= rect[1] as f64
        && x <= (rect[0] + rect[2]) as f64
        && y <= (rect[1] + rect[3]) as f64
}

fn phrase_ends_sentence(text: &str) -> bool {
    text.trim_end().ends_with([':', '.', ';', ',', '!', '?'])
}

fn group_ocr_phrases(safe_words: &[OcrWordItem]) -> Vec<(String, f64, f64, f64, f64)> {
    let mut phrases: Vec<(String, f64, f64, f64, f64, usize)> = Vec::new();
    for w in safe_words {
        let wt = w.text.trim();
        if w.w <= 0.0 || w.h <= 0.0 || wt.is_empty() {
            continue;
        }
        let merge = phrases.last().is_some_and(|(lt, lx, ly, lw, lh, wc)| {
            if *wc >= MAX_PHRASE_WORDS || phrase_ends_sentence(lt) || lt.len() + 1 + wt.len() > MAX_PHRASE_CHARS {
                return false;
            }
            let last_cy = *ly + *lh / 2.0;
            let cur_cy = w.y + w.h / 2.0;
            let same_line = (cur_cy - last_cy).abs() <= lh.max(w.h) * 0.65;
            let last_x2 = *lx + *lw;
            let gap = w.x - last_x2;
            same_line && gap >= -4.0 && gap <= lh.max(w.h) * 1.4
        });
        if merge && let Some(last) = phrases.last_mut() {
            last.0.push(' ');
            last.0.push_str(wt);
            let x2 = (last.1 + last.3).max(w.x + w.w);
            let y2 = (last.2 + last.4).max(w.y + w.h);
            last.1 = last.1.min(w.x);
            last.2 = last.2.min(w.y);
            last.3 = x2 - last.1;
            last.4 = y2 - last.2;
            last.5 += 1;
        } else {
            phrases.push((wt.to_string(), w.x, w.y, w.w, w.h, 1));
        }
    }
    phrases.into_iter().map(|(t, x, y, w, h, _)| (t, x, y, w, h)).collect()
}

/// Group contiguous same-line OCR words into read-only `AxNode`s (`id: "ocr:<n>"`,
/// `role: "text"`), skipping masked password regions and anything already covered
/// by a named accessibility element.
pub fn ocr_words_to_ax_nodes(
    words: &[OcrWordItem],
    target: TargetBinding,
    existing_rects: &[[i64; 4]],
    masked_rects: &[[f64; 4]],
) -> Vec<AxNode> {
    let safe = filter_redacted_rects(words.to_vec(), masked_rects);
    if safe.is_empty() {
        return Vec::new();
    }
    let mut nodes = Vec::new();
    for (text, x, y, w, h) in group_ocr_phrases(&safe) {
        if nodes.len() >= MAX_OCR_ELEMENTS {
            break;
        }
        let cx = x + w / 2.0;
        let cy = y + h / 2.0;
        if existing_rects.iter().any(|r| rect_contains_point(*r, cx, cy)) {
            continue;
        }
        let idx = nodes.len() + 1;
        nodes.push(AxNode {
            role: "text".into(),
            title: Some(text.clone()),
            label: Some(text),
            placeholder: None,
            id: Some(format!("ocr:{idx}")),
            value: None,
            enabled: true,
            secure: false,
            owner: Some(target),
            rect: [
                x.round() as i64,
                y.round() as i64,
                w.round().max(1.0) as i64,
                h.round().max(1.0) as i64,
            ],
            dialog: false,
            children: Vec::new(),
        });
    }
    nodes
}

/// Convert OCR words from an already-redacted frame directly into read-only
/// `AxElement` records (`role: "text"`, `id: "ocr:<n>"`) without fabricating any
/// `TargetBinding` or interactive semantics. Used for Whole-screen `ax.query`
/// fallback and Private-mode `ax.result` / `ax.elements` appending.
pub fn ocr_words_to_elements(
    words: &[OcrWordItem],
    frame_size: [u32; 2],
    existing_rects: &[[i64; 4]],
    masked_rects: &[[f64; 4]],
) -> Vec<AxElement> {
    let safe = filter_redacted_rects(words.to_vec(), masked_rects);
    if safe.is_empty() {
        return Vec::new();
    }
    let fw = i64::from(frame_size[0]);
    let fh = i64::from(frame_size[1]);
    let mut out = Vec::new();
    for (text, x, y, w, h) in group_ocr_phrases(&safe) {
        if out.len() >= MAX_OCR_ELEMENTS {
            break;
        }
        let rx = x.round() as i64;
        let ry = y.round() as i64;
        let rw = w.round().max(1.0) as i64;
        let rh = h.round().max(1.0) as i64;
        let cx = rx + rw / 2;
        let cy = ry + rh / 2;
        if cx < 0 || cy < 0 || cx >= fw || cy >= fh {
            continue;
        }
        if existing_rects
            .iter()
            .any(|r| rect_contains_point(*r, cx as f64, cy as f64))
        {
            continue;
        }
        let idx = out.len() + 1;
        out.push(AxElement {
            n: None,
            role: "text".into(),
            title: Some(text.clone()),
            label: Some(text),
            placeholder: None,
            id: Some(format!("ocr:{idx}")),
            value: None,
            enabled: None,
            dialog: None,
            x: rx,
            y: ry,
            w: rw,
            h: rh,
        });
    }
    out
}

/// Format a compact, deduplicated on-device OCR text summary for Live understanding,
/// strictly dropping any word intersecting masked/password regions first.
pub fn format_ocr_live_context_safe(report: &OcrReport, masked_rects: &[[f64; 4]], max_chars: usize) -> Option<String> {
    if !masked_rects.is_empty() {
        let safe = filter_redacted_rects(report.words.clone(), masked_rects);
        let joined = safe.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        let collapsed = joined.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            return None;
        }
        return Some(truncate_preview(&collapsed, max_chars));
    }
    format_ocr_live_context(report, max_chars)
}

/// Format a compact, deduplicated on-device OCR text summary for Live understanding.
pub fn format_ocr_live_context(report: &OcrReport, max_chars: usize) -> Option<String> {
    let collapsed = report.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    Some(truncate_preview(&collapsed, max_chars))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, x: f64, y: f64, w: f64, h: f64) -> OcrWordItem {
        OcrWordItem {
            text: text.into(),
            x,
            y,
            w,
            h,
        }
    }

    #[test]
    fn validate_bgra_input_rejects_empty_oversized_and_mismatch() {
        assert!(validate_bgra_input(0, 10, 0).is_err());
        assert!(validate_bgra_input(10, 0, 0).is_err());
        assert!(validate_bgra_input(9000, 10, 9000 * 10 * 4).is_err());
        assert!(validate_bgra_input(5000, 5000, 5000 * 5000 * 4).is_err());
        assert!(validate_bgra_input(10, 10, 399).is_err());
        assert!(validate_bgra_input(10, 10, 400).is_ok());
    }

    #[test]
    fn select_ocr_language_handles_exact_prefix_missing_and_empty() {
        let langs = vec![
            OcrLanguageInfo {
                tag: "en-US".into(),
                display_name: "English (United States)".into(),
            },
            OcrLanguageInfo {
                tag: "en-GB".into(),
                display_name: "English (United Kingdom)".into(),
            },
        ];
        assert!(select_ocr_language(&[], "en-US").is_err());

        let (sel, warn) = select_ocr_language(&langs, "auto").unwrap();
        assert!(sel.is_none() && warn.is_none());

        let (sel, warn) = select_ocr_language(&langs, "en-GB").unwrap();
        assert_eq!(sel.unwrap().tag, "en-GB");
        assert!(warn.is_none());

        let (sel, warn) = select_ocr_language(&langs, "en-IN").unwrap();
        assert_eq!(sel.unwrap().tag, "en-US");
        assert!(warn.unwrap().contains("en-IN"));

        let (sel, warn) = select_ocr_language(&langs, "hi-IN").unwrap();
        assert_eq!(sel.unwrap().tag, "en-US");
        assert!(warn.unwrap().contains("hi-IN"));
    }

    #[test]
    fn find_text_matches_ranks_single_and_multiword_phrases() {
        let words = vec![
            word("Save", 10.0, 20.0, 40.0, 18.0),
            word("Changes", 56.0, 20.0, 62.0, 18.0),
            word("Cancel", 140.0, 20.0, 50.0, 18.0),
            word("Autosave", 10.0, 80.0, 70.0, 18.0),
        ];

        let exact = find_text_matches(&words, "save", 5);
        assert_eq!(exact.len(), 2);
        assert_eq!(exact[0].text, "Save");
        assert_eq!(exact[0].score, 1.0);
        assert_eq!(exact[1].text, "Autosave");

        let phrase = find_text_matches(&words, "save changes", 5);
        assert_eq!(phrase.len(), 1);
        assert_eq!(phrase[0].text, "Save Changes");
        assert_eq!(phrase[0].x, 10.0);
        assert_eq!(phrase[0].w, 108.0);
        assert_eq!(phrase[0].cx, 64.0);
    }

    #[test]
    fn filter_redacted_rects_drops_words_overlapping_password_mask() {
        let words = vec![
            word("Username", 10.0, 10.0, 70.0, 16.0),
            word("secret123", 10.0, 50.0, 75.0, 16.0),
            word("Login", 10.0, 90.0, 45.0, 16.0),
        ];
        let masked = [[5.0, 45.0, 100.0, 26.0]];
        let safe = filter_redacted_rects(words, &masked);
        assert_eq!(safe.len(), 2);
        assert!(safe.iter().all(|w| w.text != "secret123"));
    }

    #[test]
    fn ocr_cache_reuses_same_frame_and_invalidates_on_change_scope_or_ttl() {
        let mut cache = OcrCache::default();
        let h1 = frame_fingerprint(b"frame-bytes-alpha-1");
        let h2 = frame_fingerprint(b"frame-bytes-beta-2");
        assert_ne!(h1, h2);

        let report = OcrReport {
            language: "en-US".into(),
            words: vec![word("Submit", 10.0, 10.0, 60.0, 20.0)],
            text: "Submit".into(),
            warning: None,
        };
        cache.put("private:notepad".into(), h1, 1_000, report);

        assert!(cache.get_if_fresh("private:notepad", h1, 2_500, 3_000).is_some());
        assert!(cache.get_if_fresh("private:edge", h1, 2_500, 3_000).is_none());
        assert!(cache.get_if_fresh("private:notepad", h2, 2_500, 3_000).is_none());
        assert!(cache.get_if_fresh("private:notepad", h1, 5_000, 3_000).is_none());

        cache.clear();
        assert!(cache.get_if_fresh("private:notepad", h1, 1_500, 3_000).is_none());
    }

    #[test]
    fn should_run_ocr_fallback_is_strictly_accessibility_first() {
        let target = TargetBinding {
            pid: 42,
            start_time: 100,
        };
        assert!(should_run_ocr_fallback(&[], target));

        let rich_button = AxNode {
            role: "button".into(),
            title: Some("Save".into()),
            enabled: true,
            owner: Some(target),
            rect: [10, 10, 80, 30],
            ..Default::default()
        };
        assert!(!should_run_ocr_fallback(&[rich_button], target));

        let secure_only = AxNode {
            role: "field".into(),
            title: Some("Password".into()),
            secure: true,
            enabled: true,
            owner: Some(target),
            rect: [10, 50, 120, 28],
            ..Default::default()
        };
        assert!(should_run_ocr_fallback(&[secure_only], target));

        let three_texts: Vec<AxNode> = (0..3)
            .map(|i| AxNode {
                role: "text".into(),
                title: Some(format!("Line {i}")),
                enabled: true,
                owner: Some(target),
                rect: [10, i * 24, 100, 20],
                ..Default::default()
            })
            .collect();
        assert!(!should_run_ocr_fallback(&three_texts, target));
    }

    #[test]
    fn ocr_words_to_ax_nodes_groups_phrases_skips_uia_and_redacts_passwords() {
        let target = TargetBinding {
            pid: 77,
            start_time: 900,
        };
        let words = vec![
            word("Save", 10.0, 20.0, 40.0, 18.0),
            word("Changes", 56.0, 20.0, 62.0, 18.0),
            word("hunter2", 10.0, 70.0, 60.0, 18.0),
            word("Covered", 200.0, 20.0, 70.0, 18.0),
        ];
        let existing_uia = [[190, 10, 100, 40]];
        let masked_pwd = [[5.0, 65.0, 120.0, 28.0]];

        let nodes = ocr_words_to_ax_nodes(&words, target, &existing_uia, &masked_pwd);
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].role, "text");
        assert_eq!(nodes[0].title.as_deref(), Some("Save Changes"));
        assert_eq!(nodes[0].id.as_deref(), Some("ocr:1"));
        assert_eq!(nodes[0].owner, Some(target));
        assert_eq!(nodes[0].rect, [10, 20, 108, 18]);
    }

    #[test]
    fn ocr_words_to_elements_and_safe_live_context_enforce_bounds_and_password_masks() {
        let words = vec![
            word("Export", 100.0, 200.0, 56.0, 20.0),
            word("PDF", 162.0, 200.0, 38.0, 20.0),
            word("TopSecretPw", 20.0, 80.0, 110.0, 20.0),
            word("Offscreen", 900.0, 200.0, 80.0, 20.0),
            word("Existing", 300.0, 300.0, 70.0, 20.0),
        ];
        let existing_uia = [[295, 295, 85, 30]];
        let masked_pwd = [[15.0, 75.0, 125.0, 30.0]];

        let els = ocr_words_to_elements(&words, [800, 600], &existing_uia, &masked_pwd);
        assert_eq!(els.len(), 1);
        assert_eq!(els[0].role, "text");
        assert_eq!(els[0].id.as_deref(), Some("ocr:1"));
        assert_eq!(els[0].title.as_deref(), Some("Export PDF"));
        assert_eq!(els[0].n, None);
        assert_eq!(els[0].enabled, None);

        let report = OcrReport {
            language: "en-US".into(),
            words,
            text: "Export PDF TopSecretPw Existing".into(),
            warning: None,
        };
        let safe_ctx = format_ocr_live_context_safe(&report, &masked_pwd, 420).unwrap();
        assert!(safe_ctx.contains("Export PDF"), "{safe_ctx}");
        assert!(
            !safe_ctx.contains("TopSecretPw"),
            "password leaked into OCR context: {safe_ctx}"
        );
    }

    #[test]
    fn dense_document_keeps_lower_heading_tightly_bounded_and_not_truncated() {
        let mut words = Vec::new();
        // Simulate 75 toolbar/table words sitting above the heading.
        for i in 0..75u32 {
            let row = i / 10;
            let col = i % 10;
            words.push(word(
                &format!("hdr{i}"),
                20.0 + f64::from(col) * 90.0,
                20.0 + f64::from(row) * 28.0,
                40.0,
                18.0,
            ));
        }
        // Dense paragraph line starting with "COURSE DESCRIPTION:" at y=360.
        words.push(word("COURSE", 120.0, 360.0, 72.0, 20.0));
        words.push(word("DESCRIPTION:", 198.0, 360.0, 122.0, 20.0));
        for (idx, tok) in [
            "This",
            "course",
            "provides",
            "a",
            "detailed",
            "discussion",
            "on",
            "Cloud",
        ]
        .iter()
        .enumerate()
        {
            words.push(word(tok, 330.0 + (idx as f64) * 70.0, 360.0, 56.0, 20.0));
        }

        let els = ocr_words_to_elements(&words, [1280, 720], &[], &[]);
        let heading = els
            .iter()
            .find(|e| {
                e.title
                    .as_deref()
                    .is_some_and(|t| t.to_ascii_lowercase().contains("description"))
            })
            .expect("COURSE DESCRIPTION: must not be truncated or dropped");
        assert_eq!(heading.title.as_deref(), Some("COURSE DESCRIPTION:"));
        let cx = heading.x + heading.w / 2;
        assert!(
            (120..=320).contains(&cx),
            "bounding box center drifted onto paragraph body: cx={cx}"
        );
        assert_eq!(heading.y, 360);
    }
}
