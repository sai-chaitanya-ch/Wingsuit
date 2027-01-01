//! One client session with the brain: send frames and element tables, run the
//! brain's commands through the mode gate, answer confirmations and queries.
//!
//! Defaults are the safe ones: dry-run mode (plan, post nothing), full-screen
//! capture unless the user picks Private mode, confirmations denied by a
//! client without UI, Esc twice stops everything.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::backend::{AxAction, Backends};
use crate::lines::{self, Line};
use crate::media::{self, MediaKind};
use crate::owner;
use crate::plan::{self, Mapping};
use crate::privacy::{self, AxNode, CaptureScope, FrameGuard, TargetBinding};
use crate::protocol::*;
use crate::safety::{self, ConfirmPolicy, Decision, InputArbiter, UserEvent};
use crate::transport::{Incoming, Transport};

#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// `client` in session.create, e.g. "wingsuit-windows/0.2".
    pub client_name: String,
    pub mode: Mode,
    pub scope: CaptureScope,
    pub drive_consent: bool,
    pub confirm: ConfirmPolicy,
    /// `platform` in session.create (macos, windows, linux): the brain plans
    /// ctrl shortcuts on Windows and Linux. From the client name by default.
    pub platform: Option<String>,
    /// Confirm before invoking `opener.open` for app/folder/link launches.
    pub confirm_open: bool,
    /// Optional explicit owner token proof expected from a launcher-owned brain.
    pub owner_token: Option<String>,
    /// Advertise the `draw` capability when the native overlay is active.
    pub draw: bool,
    /// Advertise `live` and `voice.out` when running a Live session.
    pub live: bool,
}

impl ClientConfig {
    pub fn new(client_name: &str) -> Self {
        ClientConfig {
            client_name: client_name.to_string(),
            mode: Mode::DryRun,
            scope: CaptureScope::FullScreen { display: 1 },
            drive_consent: false,
            confirm: ConfirmPolicy::Deny,
            confirm_open: false,
            platform: platform_of(client_name).map(str::to_string),
            owner_token: None,
            draw: false,
            live: false,
        }
    }
}

/// `start` with an owner token, when the brain did not prove it holds it.
pub const NOT_OURS: &str = "brain not verified: the program at the brain's address did not prove it is the brain \
     this launch started, so nothing was sent. Another program may hold the port; close Wingsuit and start it again";

/// The brain's close reason when it serves only the app that started it
/// (in the brain's server/__init__.py).
const OWNER_ONLY_REASON: &str = "serves only the app that started it";

/// Said instead of a bare close when another Wingsuit's brain holds the port.
pub const ANOTHER_WINGSUIT: &str = "another Wingsuit is running, and its brain serves only the Wingsuit that started it, \
     so this run sent nothing. Close that Wingsuit first (on Windows, the \"Wingsuit brain\" window on the taskbar), \
     then start Wingsuit again";

fn closed(reason: Option<String>) -> String {
    match reason {
        Some(r) => format!("brain closed the session: {r}"),
        None => "brain closed the session".into(),
    }
}

/// A session refused because another Wingsuit started the brain gets the
/// plain words; any other error stays as it is.
fn another_wingsuit(error: String) -> String {
    if error.contains(OWNER_ONLY_REASON) {
        ANOTHER_WINGSUIT.into()
    } else {
        error
    }
}

/// Drains the user's input since the last call (the OS monitor).
pub type UserMonitor = Box<dyn FnMut() -> Vec<UserEvent>>;

/// Interactive confirmation handler used by GUI clients (`ConfirmRequest`).
pub type ConfirmHandler = Box<dyn FnMut(&ConfirmRequest) -> bool + Send>;

/// Optional visual target preview accompanying a `ConfirmRequest`:
/// `(jpeg_bytes, target_x_px, target_y_px)` in the captured frame's coordinate space.
pub type ConfirmPreview = (Vec<u8>, f64, f64);

/// Enriched confirmation handler receiving an optional cropped target preview frame.
pub type ConfirmPreviewHandler = Box<dyn FnMut(&ConfirmRequest, Option<&ConfirmPreview>) -> bool + Send>;

/// Optional callback notified with global screen coordinates `(gx, gy, region)` when confirmation starts/ends.
pub type ConfirmAnchorHandler = Box<dyn FnMut(Option<(&ConfirmRequest, Option<(f64, f64, [f64; 4])>)>) + Send>;

/// One overlay instruction handed to the OS overlay backend (never posts input).
#[derive(Debug, Clone)]
pub struct OverlayDispatch {
    pub cmd_id: String,
    pub verb: String,
    pub raw: String,
    pub mapping: Option<Mapping>,
    pub element_rect: Option<[f64; 4]>,
    pub element_n: Option<u32>,
    pub is_private: bool,
}

/// Callback handling `Line::Draw` commands (`observed.via = "overlay"`).
pub type OverlayHandler = Box<dyn FnMut(&OverlayDispatch) -> Result<Value, String> + Send>;

/// Optional on-device OCR fallback invoked only after accessibility tree reads
/// (Private mode) or over the already-redacted full-screen capture (`None` target).
/// Returns read-only `AxElement` records (`role: "text"`, `id: "ocr:..."`) with
/// no fabricated `TargetBinding` or interactive semantics.
pub type OcrFallbackHandler =
    Box<dyn FnMut(Option<TargetBinding>, &[u8], [u32; 2], &[AxNode], &[[f64; 4]]) -> Vec<AxElement> + Send>;

/// Borrowed view of the latest privacy-redacted preview frame: `(seq, jpeg, redacted_rects)`.
pub type PreviewFrameRef<'a> = (u32, &'a [u8], &'a [[f64; 4]]);

const KEEP_FRAMES: usize = 16;
const KEEP_PREVIEW_FRAMES: usize = 6;
const KEEP_TABLES: usize = 8;

const POINTER_REFUSAL_HINT: &str =
    "Background pointer input refused. Check that the requested point is inside the target window and unobstructed.";
const KEYBOARD_REFUSAL_HINT: &str = "Background keyboard/text input refused. Check that the target window is still open and the intended field is selected.";

struct InputRefusal {
    cmd_id: String,
    hint: &'static str,
}

/// Only attribute refusals when the plan identifies exactly one input family.
fn refusal_hint(events: &[plan::PlannedEvent]) -> Option<&'static str> {
    let (mut pointer, mut keys) = (false, false);
    for e in events {
        match e {
            plan::PlannedEvent::MouseMove { .. }
            | plan::PlannedEvent::MouseDown { .. }
            | plan::PlannedEvent::MouseUp { .. }
            | plan::PlannedEvent::Scroll { .. } => pointer = true,
            plan::PlannedEvent::KeyDown { .. }
            | plan::PlannedEvent::KeyUp { .. }
            | plan::PlannedEvent::Unicode { .. } => keys = true,
            plan::PlannedEvent::Sleep { .. } => {}
        }
    }
    match (pointer, keys) {
        (true, false) => Some(POINTER_REFUSAL_HINT),
        (false, true) => Some(KEYBOARD_REFUSAL_HINT),
        _ => None,
    }
}

pub struct Client<T: Transport> {
    pub cfg: ClientConfig,
    t: T,
    b: Backends,
    started: Instant,
    ids: u64,
    pub session: Option<String>,
    seq: u32,
    frames: VecDeque<(u32, Mapping)>,
    preview_frames: VecDeque<(u32, Vec<u8>, Vec<[f64; 4]>)>,
    pending_targets: HashMap<String, (Target, Option<u32>)>,
    guard: FrameGuard,
    tables: VecDeque<(String, Vec<AxElement>)>,
    last_table: Option<(Vec<AxElement>, [u32; 2])>,
    table_serial: u32,
    arbiter: InputArbiter,
    /// Commands not finished yet, the running one first.
    queue: VecDeque<WireCommand>,
    /// When the `wait` at the front of the queue is over.
    wake: Option<Instant>,
    /// Results not sent yet.
    finished: Vec<CommandResult>,
    stopped: bool,
    /// The OS user-input monitor (low-level hooks on Windows), polled between
    /// brain messages and before every command, so takeover and Esc twice
    /// fire while a batch runs.
    monitor: Option<UserMonitor>,
    confirm_handler: Option<ConfirmHandler>,
    confirm_preview_handler: Option<ConfirmPreviewHandler>,
    confirm_anchor_handler: Option<ConfirmAnchorHandler>,
    overlay_handler: Option<OverlayHandler>,
    ocr_fallback_handler: Option<OcrFallbackHandler>,
    /// Local-only notes (never sent to the brain or a model).
    pub log: Vec<String>,
    pub said: Vec<String>,
    pub labels: Vec<String>,
    pub results: Vec<CommandResult>,
    pub voice_out: Vec<Vec<u8>>,
    /// Local Windows diagnostics, kept separate from the session log and wire results.
    refusals: Vec<InputRefusal>,
}

impl<T: Transport> Client<T> {
    pub fn new(cfg: ClientConfig, t: T, b: Backends) -> Self {
        let guard = FrameGuard::new(&cfg.scope);
        Client {
            cfg,
            t,
            b,
            started: Instant::now(),
            ids: 0,
            session: None,
            seq: 0,
            frames: VecDeque::new(),
            preview_frames: VecDeque::new(),
            pending_targets: HashMap::new(),
            guard,
            tables: VecDeque::new(),
            last_table: None,
            table_serial: 0,
            arbiter: InputArbiter::new(),
            queue: VecDeque::new(),
            wake: None,
            finished: Vec::new(),
            stopped: false,
            monitor: None,
            confirm_handler: None,
            confirm_preview_handler: None,
            confirm_anchor_handler: None,
            overlay_handler: None,
            ocr_fallback_handler: None,
            log: Vec::new(),
            said: Vec::new(),
            labels: Vec::new(),
            results: Vec::new(),
            voice_out: Vec::new(),
            refusals: Vec::new(),
        }
    }

    pub fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub fn stopped(&self) -> bool {
        self.stopped
    }

    pub fn set_confirm_handler(&mut self, handler: ConfirmHandler) {
        self.confirm_handler = Some(handler);
        self.confirm_preview_handler = None;
    }

    pub fn set_confirm_preview_handler(&mut self, handler: ConfirmPreviewHandler) {
        self.confirm_preview_handler = Some(handler);
        self.confirm_handler = None;
    }

    /// Attach a visual overlay anchor callback notified when confirmation begins/ends.
    pub fn set_confirm_anchor_handler(&mut self, handler: ConfirmAnchorHandler) {
        self.confirm_anchor_handler = Some(handler);
    }

    /// Attach a visual overlay backend for `Line::Draw` / `point` commands.
    pub fn set_overlay_handler(&mut self, handler: OverlayHandler) {
        self.overlay_handler = Some(handler);
    }

    /// Attach an on-device OCR fallback called strictly after `ax.tree()` reads.
    pub fn set_ocr_fallback_handler(&mut self, handler: OcrFallbackHandler) {
        self.ocr_fallback_handler = Some(handler);
    }

    /// Return the newest privacy-redacted preview JPEG, its frame sequence number,
    /// and the frame-space coordinates of any masked password regions.
    pub fn latest_preview_frame(&self) -> Option<PreviewFrameRef<'_>> {
        self.preview_frames
            .back()
            .map(|(seq, bytes, masks)| (*seq, bytes.as_slice(), masks.as_slice()))
    }

    /// Return the newest privacy-redacted preview JPEG and its frame sequence number.
    pub fn latest_preview_jpeg(&self) -> Option<(u32, &[u8])> {
        self.preview_frames
            .back()
            .map(|(seq, bytes, _)| (*seq, bytes.as_slice()))
    }

    /// Emit `draw.event` feedback back to the brain (e.g. user cleared with Esc).
    pub fn send_draw_event(&mut self, event: &DrawEvent) -> Result<(), String> {
        self.send(ev::DRAW_EVENT, event)
    }

    /// Return the frame-to-global mapping for `seq`, or the latest frame mapping.
    pub fn mapping_for(&self, seq: Option<u32>) -> Option<Mapping> {
        match seq {
            Some(s) => self.frames.iter().rev().find(|(id, _)| *id == s).map(|(_, m)| *m),
            None => self.frames.back().map(|(_, m)| *m),
        }
    }

    /// Convert a pending command's target pixel coordinate into global screen coordinates.
    pub fn pending_target_global(&self, cmd_id: Option<&str>) -> Option<(f64, f64, Option<[f64; 4]>)> {
        let id = cmd_id?;
        let (target, frame_seq) = self.pending_targets.get(id)?;
        let mapping = self.mapping_for(*frame_seq)?;
        let (gx, gy) = mapping
            .to_global(target.x.round() as i64, target.y.round() as i64)
            .ok()?;
        Some((gx, gy, Some(mapping.region)))
    }

    /// Update or clear (`""`) the active brain session's in-memory context (`memory.set`).
    /// Clearing also drops earlier task history inside the brain session.
    pub fn set_memory(&mut self, text: &str) -> Result<(), String> {
        let capped: String = text.trim().chars().take(2000).collect();
        self.send(ev::MEMORY_SET, &json!({ "text": capped }))
    }

    /// Start a real-time Live session (`live.start`).
    pub fn live_start(&mut self, provider: Option<&str>, speak: bool) -> Result<(), String> {
        self.send(
            ev::LIVE_START,
            &LiveStart {
                provider: provider.map(str::to_string),
                speak: Some(speak),
            },
        )
    }

    /// Stop the active Live session (`live.stop`).
    pub fn live_stop(&mut self) -> Result<(), String> {
        self.send(ev::LIVE_STOP, &json!({}))
    }

    /// Stream one PCM16 24 kHz mono microphone chunk into the active Live session.
    pub fn send_audio_in(&mut self, pcm: &[u8]) -> Result<(), String> {
        if pcm.is_empty() {
            return Ok(());
        }
        let msg = media::encode(MediaKind::AudioIn, self.now(), self.seq, pcm);
        self.t.send_binary(msg)
    }

    /// Send an emergency escape NACK (`computer.input.nack { scope: "escape" }`) ending both tasks and Live.
    pub fn send_escape_nack(&mut self) -> Result<(), String> {
        self.send(ev::INPUT_NACK, &json!({ "scope": "escape" }))
    }

    fn preview_for_confirm(&self, cmd_id: Option<&str>) -> Option<ConfirmPreview> {
        let id = cmd_id?;
        let (target, frame_seq) = self.pending_targets.get(id)?;
        let jpeg = match frame_seq {
            Some(seq) => self
                .preview_frames
                .iter()
                .rev()
                .find(|(s, _, _)| *s == *seq)
                .map(|(_, bytes, _)| bytes),
            None => self.preview_frames.back().map(|(_, bytes, _)| bytes),
        }?;
        Some((jpeg.clone(), target.x, target.y))
    }

    fn ask_confirm(&mut self, req: &ConfirmRequest) -> bool {
        if self.stopped {
            return false;
        }
        let preview = self.preview_for_confirm(req.cmd_id.as_deref());
        let global_target = self
            .pending_target_global(req.cmd_id.as_deref())
            .and_then(|(gx, gy, region)| Some((gx, gy, region?)));
        if let Some(cb) = self.confirm_anchor_handler.as_mut() {
            cb(Some((req, global_target)));
        }
        let ok = if let Some(handler) = self.confirm_preview_handler.as_mut() {
            handler(req, preview.as_ref())
        } else if let Some(handler) = self.confirm_handler.as_mut() {
            handler(req)
        } else {
            self.cfg.confirm == ConfirmPolicy::Approve
        };
        if let Some(cb) = self.confirm_anchor_handler.as_mut() {
            cb(None);
        }
        ok && !self.stopped
    }

    /// Stop an active run explicitly from UI Stop / Tray without needing Esc twice.
    pub fn stop_by_user(&mut self) -> Result<(), String> {
        if self.stopped {
            return Ok(());
        }
        self.stopped = true;
        let released = self.release_input();
        self.wake = None;
        let cmd_ids: Vec<String> = self.queue.drain(..).map(|c| c.cmd_id).collect();
        let at = self.now();
        self.finished.extend(cmd_ids.iter().map(|id| CommandResult {
            cmd_id: id.clone(),
            ok: false,
            at,
            error: Some("bad_command: stopped by the user".into()),
            observed: None,
        }));
        self.send(
            ev::INPUT_NACK,
            &InputNack {
                scope: NackScope::Escape,
                cmd_ids,
                released,
            },
        )?;
        self.send_results()
    }

    fn send(&mut self, kind: &str, data: &impl Serialize) -> Result<(), String> {
        self.ids += 1;
        let text = encode(kind, self.session.as_deref(), self.now(), self.ids, data);
        self.t.send_text(text)
    }

    fn binding(&self) -> Option<TargetBinding> {
        self.cfg.scope.binding()
    }

    /// Send `session.create` and wait for `session.created`.
    pub fn start(&mut self, timeout: Duration) -> Result<SessionCreated, String> {
        let mut modes = vec![Mode::DryRun];
        if self.cfg.mode != Mode::DryRun {
            modes.push(self.cfg.mode);
        }
        let target_app = match &self.cfg.scope {
            CaptureScope::Private { name, .. } => Some(name.clone()),
            CaptureScope::FullScreen { .. } => None,
        };
        let mut capabilities = vec![CAPABILITIES[0].to_string()];
        if target_app.is_some() {
            capabilities.push(CAPABILITIES[1].to_string()); // element tables need a bound target
        }
        if self.cfg.draw {
            capabilities.push(CAPABILITY_DRAW.to_string());
        }
        if self.cfg.live {
            capabilities.push(CAPABILITY_LIVE.to_string());
            capabilities.push(CAPABILITY_VOICE_OUT.to_string());
        }
        // The brain uses the first display until the frame metadata arrives.
        let mut displays = self.b.capture.displays();
        if self.cfg.platform.as_deref() == Some("windows")
            && let CaptureScope::Private { display, .. } = self.cfg.scope
            && let Some(index) = displays.iter().position(|d| d.id == display)
        {
            displays[..=index].rotate_right(1);
        }
        let mut create = SessionCreate {
            client: self.cfg.client_name.clone(),
            displays,
            modes,
            mode: self.cfg.mode,
            input_backend: if self.cfg.mode.posts_nothing() {
                "dry-run".into()
            } else {
                self.b.input.name().into()
            },
            target_app,
            capabilities,
            drive_consent: (self.cfg.mode == Mode::Drive).then_some(self.cfg.drive_consent),
            platform: self.cfg.platform.clone(),
            owner_nonce: None,
            owner_proof: None,
        };
        let mut expected = None;
        if let Some(token) = &self.cfg.owner_token {
            let nonce = owner::random_hex()?;
            create.owner_proof = Some(owner::proof(token, owner::Role::App, &nonce));
            expected = Some(owner::proof(token, owner::Role::Brain, &nonce));
            create.owner_nonce = Some(nonce);
        }
        self.send(ev::SESSION_CREATE, &create)?;
        let deadline = Instant::now() + timeout;
        let Some(expected) = expected else {
            while Instant::now() < deadline {
                let event = self.pump(deadline - Instant::now()).map_err(another_wingsuit)?;
                if let Some(BrainEvent::SessionCreated(c)) = event {
                    return Ok(c);
                }
            }
            return Err("no session.created from the brain".into());
        };
        // Until the brain proves the token, nothing it sends is acted on:
        // only session.created is read and every other event is dropped (no
        // command runs, no element table or confirmation reply goes out), as
        // in the Mac app. A brain started with a token closes a session that
        // does not prove it; one that does not answer is no more ours.
        while Instant::now() < deadline {
            let text = match self.t.recv(deadline - Instant::now()) {
                Ok(None) | Ok(Some(Incoming::Binary(_))) => continue,
                Ok(Some(Incoming::Text(t))) => t,
                Ok(Some(Incoming::Closed)) => {
                    let why = closed(self.t.close_reason());
                    return Err(another_wingsuit(format!("{NOT_OURS} ({why})")));
                }
                Err(e) => return Err(format!("{NOT_OURS} ({e})")),
            };
            let Ok(BrainEvent::SessionCreated(c)) = BrainEvent::parse(&text) else {
                continue;
            };
            if !c.owner_proof.as_deref().is_some_and(|p| owner::matches(p, &expected)) {
                return Err(NOT_OURS.into());
            }
            self.handle(&BrainEvent::SessionCreated(c.clone()))?;
            return Ok(c);
        }
        Err(format!("{NOT_OURS} (no session.created from the brain)"))
    }

    pub fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send(ev::INPUT_TEXT_APPEND, &json!({ "text": text }))
    }

    /// Stream raw 24 kHz mono PCM16 audio chunk (`MediaKind::AudioIn`) to the brain.
    pub fn send_audio_pcm(&mut self, pcm24k: &[u8]) -> Result<(), String> {
        if pcm24k.is_empty() {
            return Ok(());
        }
        self.seq += 1;
        let payload = media::encode(MediaKind::AudioIn, self.now(), self.seq, pcm24k);
        self.t.send_binary(payload)
    }

    /// Signal end of push-to-talk utterance (`input.audio.end`).
    pub fn end_audio(&mut self) -> Result<(), String> {
        self.send(ev::INPUT_AUDIO_END, &json!({}))
    }

    /// Drain any agent speech output (`MediaKind::VoiceOut` 24 kHz PCM16) received since last call.
    pub fn take_voice_out(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.voice_out)
    }

    /// Capture and send one frame if the scope allows it, then the target's
    /// element table (Private mode). Returns whether a frame was sent.
    pub fn capture_once(&mut self) -> Result<bool, String> {
        if self.stopped || self.guard.tripped().is_some() {
            return Ok(false);
        }
        // Live layout first (#748): bounds, windows and input must agree
        // with the OS right now, not with startup coordinates.
        self.b.capture.refresh();
        let display = self.cfg.scope.display();
        let bounds = self.b.capture.display_bounds(display).ok_or("unknown display")?;
        let windows = self.b.capture.windows();
        let plan = match privacy::plan_capture(&self.cfg.scope, bounds, &windows) {
            Ok(p) => p,
            Err(why) => {
                self.log.push(format!("no frame: {why:?}"));
                return Ok(false);
            }
        };
        // Commands run in this same loop, so every input acknowledged so far
        // was posted before this instant and none during the grab.
        let captured = self.now();
        let frame = self.b.capture.grab(display, &plan)?;
        if !self.guard.allow(frame.owner, self.b.probe.as_ref()) {
            self.log
                .push(format!("capture stopped: {}", self.guard.tripped().unwrap_or("guard")));
            return Ok(false);
        }
        self.seq += 1;
        let seq = self.seq;
        let size = [frame.width, frame.height];
        self.t
            .send_binary(media::encode(MediaKind::ScreenFrame, self.now(), seq, &frame.jpeg))?;
        let private = plan.keep.is_some();
        let meta = FrameMeta {
            seq,
            width: frame.width,
            height: frame.height,
            display,
            scale: frame.width as f64 / plan.region[2],
            changed_rect: self.b.capture.last_changed_rect(),
            region: private.then_some(plan.region),
            windows: plan.windows,
            captured: Some(captured),
        };
        self.send(ev::FRAME_META, &meta)?;
        self.frames.push_back((
            seq,
            Mapping {
                region: plan.region,
                frame: size,
            },
        ));
        while self.frames.len() > KEEP_FRAMES {
            self.frames.pop_front();
        }
        self.preview_frames.push_back((seq, frame.jpeg, frame.redacted_rects));
        while self.preview_frames.len() > KEEP_PREVIEW_FRAMES {
            self.preview_frames.pop_front();
        }
        if let Some(target) = self.binding() {
            self.send_table(target, seq, plan.region, size)?;
        }
        Ok(true)
    }

    fn send_table(&mut self, target: TargetBinding, seq: u32, region: [f64; 4], size: [u32; 2]) -> Result<(), String> {
        let tree = self.b.ax.tree(target, region, size)?;
        let (mut elements, mut truncated) = privacy::element_table(&tree, target, size);
        if let Some(handler) = self.ocr_fallback_handler.as_mut()
            && let Some((pseq, jpeg, masks)) = self.preview_frames.back()
            && *pseq == seq
        {
            let extra = handler(Some(target), jpeg, size, &tree, masks);
            let start_n = elements.iter().filter_map(|e| e.n).max().unwrap_or(0) + 1;
            for (next_n, mut el) in (start_n..).zip(extra) {
                if elements.len() >= privacy::MAX_ELEMENTS {
                    truncated = true;
                    break;
                }
                el.n = Some(next_n);
                elements.push(el);
            }
        }
        if self.last_table.as_ref() == Some(&(elements.clone(), size))
            && let Some((table, _)) = self.tables.back()
        {
            let table = table.clone();
            return self.send(
                ev::AX_ELEMENTS,
                &AxElements {
                    table,
                    frame_seq: seq,
                    frame: size,
                    elements: None,
                    truncated: None,
                    unchanged: Some(true),
                },
            );
        }
        self.table_serial += 1;
        let table = format!("t{}", self.table_serial);
        self.tables.push_back((table.clone(), elements.clone()));
        while self.tables.len() > KEEP_TABLES {
            self.tables.pop_front();
        }
        self.last_table = Some((elements.clone(), size));
        self.send(
            ev::AX_ELEMENTS,
            &AxElements {
                table,
                frame_seq: seq,
                frame: size,
                elements: Some(elements),
                truncated: truncated.then_some(true),
                unchanged: None,
            },
        )
    }

    /// Receive and handle at most one message, and carry on after a `wait`
    /// that is over. Returns early when a `wait` ends before `timeout`.
    pub fn pump(&mut self, timeout: Duration) -> Result<Option<BrainEvent>, String> {
        let left = |t: Instant| t.saturating_duration_since(Instant::now());
        let timeout = self.wake.map_or(timeout, |t| timeout.min(left(t)));
        let text = match self.t.recv(timeout)? {
            // Only when nothing has arrived: a stop already sent comes first.
            None => return self.run_queue().map(|_| None),
            Some(Incoming::Binary(bytes)) => {
                if let Ok((MediaKind::VoiceOut, _, _, payload)) = media::decode(&bytes)
                    && !payload.is_empty()
                {
                    self.voice_out.push(payload.to_vec());
                }
                return Ok(None);
            }
            Some(Incoming::Closed) => return Err(closed(self.t.close_reason())),
            Some(Incoming::Text(t)) => t,
        };
        let event = BrainEvent::parse(&text)?;
        self.handle(&event)?;
        Ok(Some(event))
    }

    fn handle(&mut self, event: &BrainEvent) -> Result<(), String> {
        match event {
            BrainEvent::SessionCreated(c) => self.session = Some(c.session.clone()),
            BrainEvent::Label(l) => {
                if matches!(l.label.as_str(), "Paused" | "Listening") {
                    // The task ended. As on macOS, what is left never runs and
                    // nothing stays held; the brain forgets its holds here too.
                    self.queue.clear();
                    self.wake = None;
                    self.release_input();
                }
                self.labels.push(l.label.clone());
            }
            BrainEvent::Say(s) => self.said.push(s.text.clone()),
            BrainEvent::Error(e) => self.log.push(format!("brain error {}: {}", e.code, e.message)),
            BrainEvent::SafetyStarted(s) => {
                if let Some(target) = s.target {
                    self.pending_targets.insert(s.cmd_id.clone(), (target, s.frame_seq));
                }
            }
            BrainEvent::SafetyFinished(s) => {
                if s.withdrawn == Some(true) || s.outcome.as_deref() == Some("block") {
                    self.pending_targets.remove(&s.cmd_id);
                }
            }
            BrainEvent::Commands(c) => {
                self.queue.extend(c.cmds.iter().cloned());
                self.run_queue()?;
            }
            BrainEvent::ConfirmRequest(r) => {
                let approved = self.ask_confirm(r);
                self.log.push(format!("confirm {:?}: {}", approved, r.summary));
                self.send(
                    ev::CONFIRM_REPLY,
                    &ConfirmReply {
                        confirm_id: r.confirm_id.clone(),
                        approved,
                    },
                )?;
            }
            BrainEvent::AxQuery(q) => {
                // Strictly UIA-first in Private mode; in Whole-screen mode, never
                // read another app's UIA tree — only allow read-only OCR fallback
                // over the already-redacted preview frame matching the latest seq.
                let (elements, frame) = match (self.binding(), self.frames.back().map(|(seq, m)| (*seq, *m))) {
                    (Some(target), Some((seq, m))) => {
                        let tree = self.b.ax.tree(target, m.region, m.frame)?;
                        let mut els = privacy::element_table(&tree, target, m.frame).0;
                        if let Some(handler) = self.ocr_fallback_handler.as_mut()
                            && let Some((pseq, jpeg, masks)) = self.preview_frames.back()
                            && *pseq == seq
                        {
                            els.extend(handler(Some(target), jpeg, m.frame, &tree, masks));
                        }
                        (els, Some(m.frame))
                    }
                    (None, Some((seq, m))) => {
                        let els = if let Some(handler) = self.ocr_fallback_handler.as_mut()
                            && let Some((pseq, jpeg, masks)) = self.preview_frames.back()
                            && *pseq == seq
                        {
                            handler(None, jpeg, m.frame, &[], masks)
                        } else {
                            Vec::new()
                        };
                        (els, Some(m.frame))
                    }
                    _ => (Vec::new(), None),
                };
                let app = match &self.cfg.scope {
                    CaptureScope::Private { name, .. } => Some(name.clone()),
                    CaptureScope::FullScreen { .. } => None,
                };
                self.send(
                    ev::AX_RESULT,
                    &AxResult {
                        query_id: q.query_id.clone(),
                        app,
                        elements,
                        frame,
                    },
                )?;
            }
            BrainEvent::InkDraw(_)
            | BrainEvent::LiveState(_)
            | BrainEvent::LiveTranscript(_)
            | BrainEvent::LiveActivity(_)
            | BrainEvent::TaskUpdated(_)
            | BrainEvent::Other(_) => {}
        }
        Ok(())
    }

    /// Run queued commands up to a `wait` that is not over, and send their
    /// results. It never sleeps: frames, queries and stop go on meanwhile.
    fn run_queue(&mut self) -> Result<(), String> {
        while let Some(c) = self.queue.front().cloned() {
            // The user moves first: a takeover or Esc twice since the last
            // command NACKs the rest, which then never run.
            if self.poll_user()? != Decision::Ignore {
                break;
            }
            if let Ok(Line::Wait { ms }) = lines::parse(&c.line)
                && !self.stopped
            {
                let now = Instant::now();
                if now < *self.wake.get_or_insert(now + Duration::from_millis(ms)) {
                    break;
                }
                self.wake = None;
            }
            let result = self.execute(&c);
            self.pending_targets.remove(&c.cmd_id);
            self.finished.push(result);
            self.queue.pop_front();
        }
        self.send_results()
    }

    fn send_results(&mut self) -> Result<(), String> {
        if self.finished.is_empty() {
            return Ok(());
        }
        let results = std::mem::take(&mut self.finished);
        self.results.extend(results.iter().cloned());
        self.send(ev::COMMAND_RESULTS, &CommandResults { results })
    }

    fn execute(&mut self, c: &WireCommand) -> CommandResult {
        let outcome = self.run(c);
        let at = self.now();
        match outcome {
            Ok(observed) => CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at,
                error: None,
                observed: Some(observed),
            },
            Err(error) => CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: false,
                at,
                error: Some(error),
                observed: None,
            },
        }
    }

    fn run(&mut self, c: &WireCommand) -> Result<Value, String> {
        if self.stopped {
            return Err("bad_command: stopped by the user".into());
        }
        let line = lines::parse(&c.line).map_err(|e| format!("bad_command: {e}"))?;
        if let Line::Draw { verb, raw } = &line {
            let mapping = self.mapping_for(c.frame_seq.or(c.seq));
            let (element_rect, element_n) = match &c.element {
                Some(el) => {
                    let found = self
                        .tables
                        .iter()
                        .rev()
                        .find(|(tid, _)| tid == &el.table)
                        .and_then(|(_, elems)| elems.iter().find(|e| e.n == Some(el.n)))
                        .map(|e| [e.x as f64, e.y as f64, e.w as f64, e.h as f64]);
                    (found, Some(el.n))
                }
                None => (None, None),
            };
            let dispatch = OverlayDispatch {
                cmd_id: c.cmd_id.clone(),
                verb: verb.clone(),
                raw: raw.clone(),
                mapping,
                element_rect,
                element_n,
                is_private: self.binding().is_some(),
            };
            if let Some(handler) = self.overlay_handler.as_mut() {
                return handler(&dispatch);
            }
            return Ok(json!({ "via": "noop" }));
        }
        if !line.posts_input() {
            return Ok(json!({ "via": "noop" }));
        }
        let target = self.binding();
        safety::check_mode(self.cfg.mode, c.mode, self.cfg.drive_consent, target.is_some())?;
        if line.is_element() {
            return self.run_element(c, &line);
        }
        if matches!(&line, Line::Release { key } if key == "all") {
            if self.cfg.mode == Mode::DryRun {
                return Ok(json!({ "via": "dry-run", "planned": ["release all"] }));
            }
            // The brain's own `release all` ends a drag where the pointer is.
            let released = self.release(false);
            return Ok(json!({ "via": "hid-events", "released": released }));
        }
        if let Line::Open { target } = &line {
            return self.open(&c.cmd_id, target);
        }
        let seq = c.frame_seq.or(c.seq).ok_or("no_frame_mapping")?;
        let mapping = self
            .frames
            .iter()
            .find(|(s, _)| *s == seq)
            .map(|(_, m)| *m)
            .ok_or("no_frame_mapping")?;
        let events = plan::plan(&line, &mapping)?;
        if self.cfg.mode == Mode::DryRun {
            let planned: Vec<String> = events.iter().map(ToString::to_string).collect();
            return Ok(json!({ "via": "dry-run", "planned": planned }));
        }
        match self.b.input.post(&events, self.cfg.mode, target) {
            Ok(via) => Ok(json!({ "via": via })),
            Err(e) => {
                // Part of the events may have gone out: let go of anything
                // the agent still holds before reporting the failure.
                let released = self.release_input();
                if !released.is_empty() {
                    self.log.push(format!("released after a failed post: {released:?}"));
                }
                if self.cfg.platform.as_deref() == Some("windows")
                    && self.cfg.mode == Mode::Background
                    && e == "off_target_window"
                    && let Some(hint) = refusal_hint(&events)
                {
                    self.refusals.push(InputRefusal {
                        cmd_id: c.cmd_id.clone(),
                        hint,
                    });
                }
                Err(e)
            }
        }
    }

    /// Let go of every key and button the agent holds (drive mode), as a stop
    /// does: a held mouse button goes back to where it went down first.
    /// Returns the names released; a failure is logged, never fatal.
    pub fn release_input(&mut self) -> Vec<String> {
        self.release(true)
    }

    fn release(&mut self, back: bool) -> Vec<String> {
        if self.cfg.mode.posts_nothing() {
            return Vec::new();
        }
        let res = if back {
            self.b.input.let_go()
        } else {
            self.b.input.release_all()
        };
        match res {
            Ok(names) => names,
            Err(e) => {
                self.log.push(format!("release failed: {e}"));
                Vec::new()
            }
        }
    }

    /// The OS user-input monitor, polled between brain messages and before
    /// every command.
    pub fn set_user_monitor(&mut self, monitor: UserMonitor) {
        self.monitor = Some(monitor);
    }

    /// Feed everything the user did since the last poll to the session.
    /// Returns the strongest decision (KillAll over Interrupt over Ignore).
    pub fn poll_user(&mut self) -> Result<Decision, String> {
        let events = match self.monitor.as_mut() {
            Some(m) => m(),
            None => return Ok(Decision::Ignore),
        };
        let mut strongest = Decision::Ignore;
        for e in events {
            match self.on_user_event(e)? {
                Decision::KillAll => strongest = Decision::KillAll,
                Decision::Interrupt if strongest == Decision::Ignore => strongest = Decision::Interrupt,
                _ => {}
            }
        }
        Ok(strongest)
    }

    /// `open "name"`: no input events. A session with a target app opens only
    /// that app (`Notepad` is `notepad.exe`). Dry-run plans it; acting runs
    /// through the validated `AppOpener` backend when present.
    fn open(&mut self, cmd_id: &str, name: &str) -> Result<Value, String> {
        let app = |s: &str| s.trim().to_lowercase().trim_end_matches(".exe").to_string();
        let scope_target = match &self.cfg.scope {
            CaptureScope::Private { name: target, .. } => {
                if app(name) != app(target) {
                    return Err("off_target_app".into());
                }
                Some(target.clone())
            }
            CaptureScope::FullScreen { .. } => None,
        };
        if self.cfg.mode == Mode::DryRun {
            if let Some(opener) = self.b.opener.as_ref() {
                opener.validate(name)?;
            }
            return Ok(json!({ "via": "dry-run", "planned": ["open"] }));
        }
        let needs_confirm = match self.b.opener.as_ref() {
            Some(opener) => {
                opener.validate(name)?;
                self.cfg.confirm_open || opener.needs_confirm(name)
            }
            None => return Err("bad_command: this client cannot open apps or folders yet".into()),
        };
        if needs_confirm {
            let req = ConfirmRequest {
                confirm_id: format!("open-{cmd_id}"),
                cmd_id: Some(cmd_id.to_string()),
                summary: format!("Launch application or open target: \"{}\"", name.trim()),
                countdown_s: 60.0,
            };
            let approved = self.ask_confirm(&req);
            self.log.push(format!("confirm {:?}: {}", approved, req.summary));
            if !approved {
                return Err("bad_command: application launch denied by user".into());
            }
        }
        let opener = self
            .b
            .opener
            .as_mut()
            .ok_or("bad_command: this client cannot open apps or folders yet")?;
        let opened = opener.open(name, self.cfg.mode, scope_target.as_deref())?;
        let mut out = json!({
            "via": "launcher",
            "open": opened.kind,
        });
        if self.cfg.mode == Mode::Drive
            && let Some(app_name) = opened.app_name
        {
            out["opened_app"] = Value::String(app_name);
        }
        Ok(out)
    }

    fn run_element(&mut self, c: &WireCommand, line: &Line) -> Result<Value, String> {
        let target = self.binding().ok_or("no_target_app")?;
        let r = c.element.as_ref().ok_or("bad_command: element line without a table")?;
        let n = match line {
            Line::PressElement { n } | Line::TypeElement { n, .. } | Line::FocusElement { n } => *n,
            _ => unreachable!(),
        };
        if n != r.n {
            return Err("bad_command: element id differs from the table reference".into());
        }
        let (_, table) = self.tables.iter().find(|(t, _)| *t == r.table).ok_or("stale_target")?;
        let el = table.iter().find(|e| e.n == Some(n)).cloned().ok_or("stale_target")?;
        // Re-read: the element must still be there with the same role, name and frame.
        let m = self.frames.back().map(|(_, m)| *m).ok_or("no_frame_mapping")?;
        let tree = self.b.ax.tree(target, m.region, m.frame)?;
        let (now, _) = privacy::element_table(&tree, target, m.frame);
        let same = |e: &AxElement| {
            e.role == el.role
                && (
                    e.title.as_ref(),
                    e.label.as_ref(),
                    e.placeholder.as_ref(),
                    e.id.as_ref(),
                ) == (
                    el.title.as_ref(),
                    el.label.as_ref(),
                    el.placeholder.as_ref(),
                    el.id.as_ref(),
                )
                && (e.x - el.x).abs() <= 1
                && (e.y - el.y).abs() <= 1
                && (e.w - el.w).abs() <= 1
                && (e.h - el.h).abs() <= 1
        };
        let current = now.into_iter().find(same).ok_or("stale_target")?;
        let action = match line {
            Line::PressElement { .. } => AxAction::Press,
            Line::FocusElement { .. } => AxAction::Focus,
            Line::TypeElement { text, .. } => AxAction::Insert(text.clone()),
            _ => unreachable!(),
        };
        if current.enabled == Some(false) && action != AxAction::Focus {
            return Err("element_disabled".into());
        }
        // Background mode must not steal foreground focus (#747): a Focus
        // action (or Press on a text field, which focuses) is refused
        // recoverably so the planner can use coordinates or ask for Drive.
        // Dry-run above already planned it without posting anything.
        if self.cfg.mode == Mode::Background
            && (matches!(action, AxAction::Focus)
                || (matches!(action, AxAction::Press)
                    && matches!(current.role.as_str(), "field" | "combobox" | "document")))
        {
            return Err(
                "background_focus: focusing would steal the foreground in Background mode; use coordinates or Drive mode"
                    .into(),
            );
        }
        let read_back = json!({ "role": current.role, "title": current.title, "label": current.label });
        if self.cfg.mode == Mode::DryRun {
            let verb = match action {
                AxAction::Press => "press",
                AxAction::Focus => "focus",
                AxAction::Insert(_) => "insert",
            };
            return Ok(json!({ "via": "dry-run", "planned": [format!("ax {verb} #{n}")], "element": read_back }));
        }
        let via = self.b.ax.act(target, &current, &action)?;
        Ok(json!({ "via": via, "element": read_back }))
    }

    /// Feed one user input event from the OS monitor. Esc twice stops the
    /// session for good; other user input NACKs what is in flight.
    ///
    /// Takeover follows the macOS client: it applies while commands are in
    /// flight or the agent holds a key or button, and not in background or
    /// guide mode (the user keeps working elsewhere there). Esc twice applies
    /// in every mode. Both let go of whatever the agent holds.
    pub fn on_user_event(&mut self, e: UserEvent) -> Result<Decision, String> {
        let interrupts = !matches!(self.cfg.mode, Mode::Background | Mode::Guide);
        let busy = interrupts && (!self.queue.is_empty() || !self.b.input.held().is_empty());
        let d = self.arbiter.observe(e, busy);
        let scope = match d {
            Decision::Ignore => return Ok(d),
            Decision::Interrupt => NackScope::UserInput,
            Decision::KillAll => {
                self.stopped = true;
                NackScope::Escape
            }
        };
        let released = self.release_input();
        self.wake = None;
        let cmd_ids: Vec<String> = self.queue.drain(..).map(|c| c.cmd_id).collect();
        let at = self.now();
        self.finished.extend(cmd_ids.iter().map(|id| CommandResult {
            cmd_id: id.clone(),
            ok: false,
            at,
            error: Some("bad_command: interrupted by the user".into()),
            observed: None,
        }));
        let nack = InputNack {
            scope,
            cmd_ids,
            released,
        };
        self.send(ev::INPUT_NACK, &nack)?;
        self.send_results()?;
        Ok(d)
    }

    /// `client.state` with the pointer and held keys. `frontmost` is the
    /// frontmost app instance; only the target's name is ever sent.
    pub fn send_state(
        &mut self,
        held: Vec<String>,
        pointer: Point,
        frontmost: Option<TargetBinding>,
    ) -> Result<(), String> {
        let state = ClientState {
            held,
            frontmost_app: privacy::frontmost_for_wire(frontmost, &self.cfg.scope),
            pointer,
            drive_consent: (self.cfg.mode == Mode::Drive).then_some(self.cfg.drive_consent),
        };
        self.send(ev::CLIENT_STATE, &state)
    }

    /// The CLI prints these once at exit, after releasing input.
    pub fn refusal_hints(&self) -> impl Iterator<Item = String> + '_ {
        self.refusals.iter().map(|r| format!("{}: {}", r.cmd_id, r.hint))
    }
}

/// Exit, an error or a panic: never leave a key or button down.
impl<T: Transport> Drop for Client<T> {
    fn drop(&mut self) {
        let _ = self.release_input();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_hint_needs_one_unambiguous_input_family() {
        use crate::lines::parse;
        use crate::plan::plan;
        let m = Mapping {
            region: [0.0, 0.0, 10.0, 10.0],
            frame: [10, 10],
        };
        let planned = |l: &str| plan(&parse(l).unwrap(), &m).unwrap();
        assert_eq!(refusal_hint(&planned("click 1 1")), Some(POINTER_REFUSAL_HINT));
        assert_eq!(refusal_hint(&planned(r#"type "x""#)), Some(KEYBOARD_REFUSAL_HINT));
        assert_eq!(refusal_hint(&planned("press a")), Some(KEYBOARD_REFUSAL_HINT));
        assert_eq!(refusal_hint(&planned("wait 10")), None, "sleeps only");
        assert_eq!(refusal_hint(&[]), None, "nothing to post");
        let mixed = [planned("click 1 1"), planned("press a")].concat();
        assert_eq!(refusal_hint(&mixed), None, "both families: no guess");
    }

    #[test]
    fn confirm_handler_gates_approval_and_fails_closed_when_stopped() {
        use crate::fakes;
        use crate::transport::{Incoming, mem_pair};

        let (transport, mut brain) = mem_pair();
        let mut c = Client::new(ClientConfig::new("test"), transport, fakes::backends(None).0);
        c.set_confirm_handler(Box::new(|req| req.summary.contains("allow-me")));

        brain
            .send_text(encode(
                ev::CONFIRM_REQUEST,
                None,
                0.0,
                1,
                &ConfirmRequest {
                    confirm_id: "c1".into(),
                    cmd_id: None,
                    summary: "please allow-me".into(),
                    countdown_s: 30.0,
                },
            ))
            .unwrap();
        let _ = c.pump(Duration::from_millis(50)).unwrap();
        let Some(Incoming::Text(reply1)) = brain.recv(Duration::from_millis(50)).unwrap() else {
            panic!("expected reply1");
        };
        assert!(reply1.contains("\"approved\":true"), "{reply1}");

        c.stop_by_user().unwrap();
        while let Ok(Some(_)) = brain.recv(Duration::from_millis(10)) {}
        brain
            .send_text(encode(
                ev::CONFIRM_REQUEST,
                None,
                0.1,
                2,
                &ConfirmRequest {
                    confirm_id: "c2".into(),
                    cmd_id: None,
                    summary: "please allow-me".into(),
                    countdown_s: 30.0,
                },
            ))
            .unwrap();
        let _ = c.pump(Duration::from_millis(50)).unwrap();
        let Some(Incoming::Text(reply2)) = brain.recv(Duration::from_millis(50)).unwrap() else {
            panic!("expected reply2");
        };
        assert!(reply2.contains("\"approved\":false"), "{reply2}");
    }

    #[test]
    fn confirm_preview_matches_safety_started_target_and_set_memory_emits() {
        use crate::fakes;
        use crate::transport::{Incoming, mem_pair};
        use std::sync::{Arc, Mutex};

        let (transport, mut brain) = mem_pair();
        let mut c = Client::new(ClientConfig::new("test"), transport, fakes::backends(None).0);
        let seen = Arc::new(Mutex::new(Vec::<(String, Option<(Vec<u8>, f64, f64)>)>::new()));
        let seen_cb = Arc::clone(&seen);
        c.set_confirm_preview_handler(Box::new(move |req, preview| {
            seen_cb.lock().unwrap().push((req.confirm_id.clone(), preview.cloned()));
            true
        }));

        // Populate preview_frames with a synthetic JPEG for seq 1.
        c.preview_frames
            .push_back((1, vec![0xFF, 0xD8, 0x01, 0x02], Vec::new()));

        brain
            .send_text(encode(
                ev::SAFETY_STARTED,
                None,
                0.0,
                1,
                &SafetyEvent {
                    cmd_id: "cmd-7".into(),
                    risk: None,
                    outcome: None,
                    reason: None,
                    target: Some(Target {
                        x: 120.0,
                        y: 64.0,
                        display: Some(1),
                    }),
                    frame_seq: Some(1),
                    withdrawn: None,
                },
            ))
            .unwrap();
        let _ = c.pump(Duration::from_millis(50)).unwrap();

        brain
            .send_text(encode(
                ev::CONFIRM_REQUEST,
                None,
                0.1,
                2,
                &ConfirmRequest {
                    confirm_id: "cf-7".into(),
                    cmd_id: Some("cmd-7".into()),
                    summary: "click delete".into(),
                    countdown_s: 30.0,
                },
            ))
            .unwrap();
        let _ = c.pump(Duration::from_millis(50)).unwrap();
        let _ = brain.recv(Duration::from_millis(50)).unwrap();

        let got = seen.lock().unwrap().clone();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "cf-7");
        let (jpeg, tx, ty) = got[0].1.clone().expect("expected target preview");
        assert_eq!(jpeg, vec![0xFF, 0xD8, 0x01, 0x02]);
        assert_eq!((tx, ty), (120.0, 64.0));

        // Withdrawn safety event clears pending target.
        brain
            .send_text(encode(
                ev::SAFETY_FINISHED,
                None,
                0.2,
                3,
                &SafetyEvent {
                    cmd_id: "cmd-7".into(),
                    risk: None,
                    outcome: Some("block".into()),
                    reason: None,
                    target: None,
                    frame_seq: None,
                    withdrawn: Some(true),
                },
            ))
            .unwrap();
        let _ = c.pump(Duration::from_millis(50)).unwrap();
        assert!(!c.pending_targets.contains_key("cmd-7"));

        // set_memory emits memory.set.
        c.set_memory("  prefer dark mode  ").unwrap();
        let Some(Incoming::Text(mem_msg)) = brain.recv(Duration::from_millis(50)).unwrap() else {
            panic!("expected memory.set");
        };
        assert!(mem_msg.contains("\"type\":\"memory.set\""), "{mem_msg}");
        assert!(mem_msg.contains("prefer dark mode"), "{mem_msg}");
    }

    #[test]
    fn draw_capability_overlay_handler_and_confirm_anchor_work() {
        use crate::fakes;
        use crate::transport::mem_pair;
        use std::sync::{Arc, Mutex};

        let mut cfg = ClientConfig::new("wingsuit-windows/0.3");
        cfg.mode = Mode::Guide;
        cfg.draw = true;
        let (backends, _) = fakes::backends(None);
        let (client_t, mut brain) = mem_pair();
        let mut c = Client::new(cfg, client_t, backends);
        let got_draws = Arc::new(Mutex::new(Vec::<String>::new()));
        let got_draws_c = Arc::clone(&got_draws);
        c.set_overlay_handler(Box::new(move |d| {
            got_draws_c.lock().unwrap().push(d.raw.clone());
            Ok(json!({ "via": "overlay" }))
        }));
        let anchors = Arc::new(Mutex::new(Vec::<bool>::new()));
        let anchors_c = Arc::clone(&anchors);
        c.set_confirm_anchor_handler(Box::new(move |info| {
            anchors_c.lock().unwrap().push(info.is_some());
        }));
        c.set_confirm_handler(Box::new(|_| false));

        // Frame 1 mapping: 1000x500 -> global 0,0..2000,1000 (2x scale).
        c.frames.push_back((
            1,
            Mapping {
                region: [0.0, 0.0, 2000.0, 1000.0],
                frame: [1000, 500],
            },
        ));
        c.handle(&BrainEvent::Commands(Commands {
            frame_seq: Some(1),
            cmds: vec![WireCommand {
                cmd_id: "d1".into(),
                line: r#"step 1 100 100 "Click here""#.into(),
                seq: Some(1),
                frame_seq: Some(1),
                mode: Some(Mode::Guide),
                target: None,
                element: None,
            }],
        }))
        .unwrap();
        assert_eq!(
            got_draws.lock().unwrap().as_slice(),
            &[r#"step 1 100 100 "Click here""#]
        );
        assert_eq!(
            c.results[0]
                .observed
                .as_ref()
                .and_then(|v| v.get("via"))
                .and_then(|v| v.as_str()),
            Some("overlay")
        );

        // Confirm anchor notified with Some(...) on start and None on end.
        c.handle(&BrainEvent::SafetyStarted(SafetyEvent {
            cmd_id: "cf1".into(),
            risk: None,
            outcome: None,
            reason: None,
            target: Some(Target {
                x: 200.0,
                y: 100.0,
                display: Some(1),
            }),
            frame_seq: Some(1),
            withdrawn: None,
        }))
        .unwrap();
        assert_eq!(
            c.pending_target_global(Some("cf1"))
                .map(|(x, y, _)| (x.round(), y.round())),
            Some((401.0, 201.0))
        );
        c.handle(&BrainEvent::ConfirmRequest(ConfirmRequest {
            confirm_id: "cfm1".into(),
            cmd_id: Some("cf1".into()),
            summary: "click Save".into(),
            countdown_s: 30.0,
        }))
        .unwrap();
        let _ = brain.recv(Duration::from_millis(50));
        assert_eq!(*anchors.lock().unwrap(), vec![true, false]);
    }

    #[test]
    fn live_session_events_audio_in_and_stop_work() {
        use crate::fakes;
        use crate::transport::{Incoming, mem_pair};

        let mut cfg = ClientConfig::new("wingsuit-windows/0.3");
        cfg.live = true;
        let (client_t, mut brain) = mem_pair();
        let mut c = Client::new(cfg, client_t, fakes::backends(None).0);

        c.live_start(Some("gemini-live:gemini-live-1"), true).unwrap();
        let Some(Incoming::Text(start_msg)) = brain.recv(Duration::from_millis(50)).unwrap() else {
            panic!("expected live.start");
        };
        assert!(start_msg.contains("\"type\":\"live.start\""), "{start_msg}");
        assert!(start_msg.contains("gemini-live:gemini-live-1"), "{start_msg}");
        assert!(start_msg.contains("\"speak\":true"), "{start_msg}");

        c.send_audio_in(&[1u8; 64]).unwrap();
        let Some(Incoming::Binary(bin)) = brain.recv(Duration::from_millis(50)).unwrap() else {
            panic!("expected binary AudioIn");
        };
        let (kind, _, _, payload) = media::decode(&bin).unwrap();
        assert_eq!(kind, MediaKind::AudioIn);
        assert_eq!(payload.len(), 64);

        brain
            .send_text(encode(
                ev::LIVE_STATE,
                None,
                0.1,
                1,
                &LiveState {
                    on: true,
                    provider: Some("gemini-live:gemini-live-1".into()),
                    fps: Some(1.0),
                    audio_rate: Some(24000),
                    error: None,
                },
            ))
            .unwrap();
        let ev = c.pump(Duration::from_millis(50)).unwrap();
        assert!(matches!(ev, Some(BrainEvent::LiveState(s)) if s.on && s.fps == Some(1.0)));

        brain
            .send_text(encode(
                ev::LIVE_TRANSCRIPT,
                None,
                0.2,
                2,
                &LiveTranscript {
                    role: "agent".into(),
                    text: "I see Notepad open.".into(),
                    r#final: Some(true),
                },
            ))
            .unwrap();
        let ev2 = c.pump(Duration::from_millis(50)).unwrap();
        assert!(matches!(ev2, Some(BrainEvent::LiveTranscript(t)) if t.role == "agent" && t.r#final == Some(true)));

        brain
            .send_text(encode(
                ev::LIVE_ACTIVITY,
                None,
                0.3,
                3,
                &LiveActivity {
                    who: "agent".into(),
                    active: false,
                    interrupted: Some(true),
                },
            ))
            .unwrap();
        let ev3 = c.pump(Duration::from_millis(50)).unwrap();
        assert!(matches!(ev3, Some(BrainEvent::LiveActivity(a)) if a.interrupted == Some(true)));

        c.live_stop().unwrap();
        let Some(Incoming::Text(stop_msg)) = brain.recv(Duration::from_millis(50)).unwrap() else {
            panic!("expected live.stop");
        };
        assert!(stop_msg.contains("\"type\":\"live.stop\""), "{stop_msg}");
    }

    #[test]
    fn ocr_fallback_handler_supplements_ax_query_with_redacted_preview_jpeg() {
        use crate::fakes;
        use crate::runner::FAKE_TARGET;
        use crate::transport::{Incoming, mem_pair};

        let (t, mut brain) = mem_pair();
        let (b, _) = fakes::backends(Some(FAKE_TARGET));
        let mut cfg = ClientConfig::new("wingsuit-test/0.1");
        cfg.scope = CaptureScope::Private {
            display: 1,
            binding: FAKE_TARGET,
            name: "Fake".into(),
        };
        let mut c = Client::new(cfg, t, b);
        c.frames.push_back((
            1,
            Mapping {
                region: [0.0, 0.0, 800.0, 600.0],
                frame: [800, 600],
            },
        ));
        c.preview_frames
            .push_back((1, vec![0xFF, 0xD8, 0xAA, 0xBB], vec![[10.0, 20.0, 100.0, 30.0]]));
        assert_eq!(c.latest_preview_jpeg().unwrap().0, 1);

        let seen_jpeg = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_clone = std::sync::Arc::clone(&seen_jpeg);
        let seen_masks = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let masks_clone = std::sync::Arc::clone(&seen_masks);
        c.set_ocr_fallback_handler(Box::new(move |target, jpeg, _frame, _tree, masks| {
            assert_eq!(target, Some(FAKE_TARGET));
            *seen_clone.lock().unwrap() = jpeg.to_vec();
            *masks_clone.lock().unwrap() = masks.to_vec();
            vec![AxElement {
                n: None,
                role: "text".into(),
                title: Some("Canvas Submit".into()),
                label: Some("Canvas Submit".into()),
                placeholder: None,
                id: Some("ocr:1".into()),
                value: None,
                enabled: None,
                dialog: None,
                x: 120,
                y: 240,
                w: 100,
                h: 28,
            }]
        }));

        brain
            .send_text(encode(
                ev::AX_QUERY,
                None,
                0.1,
                1,
                &AxQuery {
                    query_id: "q1".into(),
                    app: Some("Fake".into()),
                },
            ))
            .unwrap();
        let _ = c.pump(Duration::from_millis(50)).unwrap();
        assert_eq!(*seen_jpeg.lock().unwrap(), vec![0xFF, 0xD8, 0xAA, 0xBB]);
        assert_eq!(*seen_masks.lock().unwrap(), vec![[10.0, 20.0, 100.0, 30.0]]);
        let Some(Incoming::Text(reply)) = brain.recv(Duration::from_millis(50)).unwrap() else {
            panic!("expected ax.result");
        };
        assert!(reply.contains("\"id\":\"ocr:1\""), "{reply}");
        assert!(reply.contains("Canvas Submit"), "{reply}");
    }

    #[test]
    fn full_screen_ax_query_uses_redacted_ocr_without_reading_uia() {
        use crate::fakes;
        use crate::transport::{Incoming, mem_pair};

        let (t, mut brain) = mem_pair();
        let (b, handles) = fakes::backends(None);
        let cfg = ClientConfig::new("wingsuit-test/0.1"); // FullScreen scope
        let mut c = Client::new(cfg, t, b);
        c.frames.push_back((
            7,
            Mapping {
                region: [0.0, 0.0, 1280.0, 720.0],
                frame: [1280, 720],
            },
        ));
        c.preview_frames
            .push_back((7, vec![0xFF, 0xD8, 0x09, 0x08], vec![[50.0, 50.0, 200.0, 32.0]]));

        c.set_ocr_fallback_handler(Box::new(|target, _jpeg, frame, tree, masks| {
            assert!(target.is_none(), "FullScreen OCR must not forge a target binding");
            assert!(tree.is_empty(), "FullScreen OCR must not read other apps' UIA trees");
            assert_eq!(frame, [1280, 720]);
            assert_eq!(masks, &[[50.0, 50.0, 200.0, 32.0]]);
            vec![AxElement {
                n: None,
                role: "text".into(),
                title: Some("Open File".into()),
                label: Some("Open File".into()),
                placeholder: None,
                id: Some("ocr:1".into()),
                value: None,
                enabled: None,
                dialog: None,
                x: 400,
                y: 300,
                w: 90,
                h: 24,
            }]
        }));

        brain
            .send_text(encode(
                ev::AX_QUERY,
                None,
                0.1,
                1,
                &AxQuery {
                    query_id: "q_fs".into(),
                    app: None,
                },
            ))
            .unwrap();
        let _ = c.pump(Duration::from_millis(50)).unwrap();
        assert!(
            handles.ax_reads.borrow().is_empty(),
            "UIA must never be read in FullScreen mode"
        );
        let Some(Incoming::Text(reply)) = brain.recv(Duration::from_millis(50)).unwrap() else {
            panic!("expected ax.result");
        };
        assert!(reply.contains("\"id\":\"ocr:1\""), "{reply}");
        assert!(reply.contains("Open File"), "{reply}");

        // Stale preview frame seq must NOT be reused!
        c.frames.push_back((
            8,
            Mapping {
                region: [0.0, 0.0, 1280.0, 720.0],
                frame: [1280, 720],
            },
        ));
        brain
            .send_text(encode(
                ev::AX_QUERY,
                None,
                0.2,
                2,
                &AxQuery {
                    query_id: "q_stale".into(),
                    app: None,
                },
            ))
            .unwrap();
        let _ = c.pump(Duration::from_millis(50)).unwrap();
        let Some(Incoming::Text(stale_reply)) = brain.recv(Duration::from_millis(50)).unwrap() else {
            panic!("expected ax.result");
        };
        assert!(stale_reply.contains("\"elements\":[]"), "{stale_reply}");
    }
}
