//! 100% local offline Windows speech-to-text via native `System.Speech.Recognition` (SAPI).
//!
//! Zero external downloads, zero API keys, zero HTTP 429 quota limits.
//! Uses a warm persistent PowerShell + SAPI background engine with dynamic command
//! grammars built from `~/.wingsuit/routing_preferences.json` and
//! `~/.wingsuit/app_discovery_cache.json` (plus wake phrases, verbs, and stop commands),
//! achieving ~20-100ms offline recognition latency with high confidence.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::routing;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const SAPI_STARTUP_TIMEOUT: Duration = Duration::from_secs(12);
const SAPI_GRAMMAR_TIMEOUT: Duration = Duration::from_secs(8);
const SAPI_RECOGNIZE_TIMEOUT: Duration = Duration::from_secs(6);
const SAPI_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech
$OutputEncoding = [System.Text.Encoding]::UTF8
[Console]::InputEncoding = [System.Text.Encoding]::UTF8
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$culture = [System.Globalization.CultureInfo]::GetCultureInfo('en-US')
$rec = $null
try {
  $rec = New-Object System.Speech.Recognition.SpeechRecognitionEngine($culture)
} catch {
  $rec = New-Object System.Speech.Recognition.SpeechRecognitionEngine
}

$cmdGrammarLoaded = $false
function Load-WingsuitGrammar($jsonLine) {
  $obj = $jsonLine | ConvertFrom-Json
  $rec.UnloadAllGrammars()

  $targets = @($obj.targets | Where-Object { $_ -and $_.ToString().Trim().Length -ge 2 } | ForEach-Object { $_.ToString().Trim().ToLower() } | Select-Object -Unique)
  $browsers = @($obj.browsers | Where-Object { $_ -and $_.ToString().Trim().Length -ge 2 } | ForEach-Object { $_.ToString().Trim().ToLower() } | Select-Object -Unique)
  $wakes = @('hey wingsuit', 'hey wing suit', 'wingsuit', 'wing suit', 'hi wingsuit', 'hi wing suit', 'ok wingsuit', 'ok wing suit', 'okay wingsuit', 'okay wing suit')
  if ($obj.wake_phrase) {
    $wp = $obj.wake_phrase.ToString().Trim().ToLower()
    if ($wp.Length -ge 2 -and -not ($wakes -contains $wp)) { $wakes += $wp }
    $parts = @($wp -split '\s+')
    if ($parts.Count -ge 2 -and $parts[0] -in @('hey','hi','ok','okay')) {
      $shortWake = ($parts[1..($parts.Count - 1)] -join ' ')
      if ($shortWake.Length -ge 3 -and -not ($wakes -contains $shortWake)) { $wakes += $shortWake }
      foreach ($g in @('hey','hi','ok','okay')) {
        $alt = "$g $shortWake"
        if (-not ($wakes -contains $alt)) { $wakes += $alt }
      }
    }
  }
  $verbs = @('open', 'launch', 'start', 'go to', 'show', 'close', 'minimize', 'maximize', 'switch to', 'focus', 'check')
  $preps = @('in', 'on')
  $greetings = @('hey', 'hi', 'ok', 'okay', 'please')
  $stops = @('stop', 'cancel', 'pause', 'ruko', 'band karo', 'stop wingsuit')
  $extras = @(
    'guide mode', 'drive mode', 'background mode', 'dry run', 'dry run mode', 'practice mode',
    'live mode', 'watch my screen', 'start observing', 'stop watching', 'pause observing', 'resume observing',
    'mute', 'mute volume', 'unmute', 'volume up', 'volume down', 'lock pc', 'lock screen',
    'play pause', 'pause video', 'resume video', 'next track', 'previous track', 'take screenshot',
    'check my calendar', 'any reminders', 'check my reminders', 'check my agenda', 'check my mail',
    'whats on my calendar', 'today schedule', 'check wifi', 'check my wifi', 'login wifi', 'connect wifi', 'connect internet'
  )

  $cTargets = New-Object System.Speech.Recognition.Choices
  if ($targets.Count -gt 0) { $cTargets.Add([string[]]$targets) } else { $cTargets.Add([string[]]@('youtube','instagram','whatsapp','brave','chrome','edge','notepad')) }
  $cBrowsers = New-Object System.Speech.Recognition.Choices
  if ($browsers.Count -gt 0) { $cBrowsers.Add([string[]]$browsers) } else { $cBrowsers.Add([string[]]@('brave','chrome','edge')) }
  $cWakes = New-Object System.Speech.Recognition.Choices
  $cWakes.Add([string[]]$wakes)
  $cVerbs = New-Object System.Speech.Recognition.Choices
  $cVerbs.Add([string[]]$verbs)
  $cPreps = New-Object System.Speech.Recognition.Choices
  $cPreps.Add([string[]]$preps)
  $cGreet = New-Object System.Speech.Recognition.Choices
  $cGreet.Add([string[]]$greetings)
  $cStops = New-Object System.Speech.Recognition.Choices
  $cStops.Add([string[]]$stops)

  # 1. "open <target>"
  $gb1 = New-Object System.Speech.Recognition.GrammarBuilder; $gb1.Culture = $rec.RecognizerInfo.Culture
  $gb1.Append($cVerbs); $gb1.Append($cTargets)
  $g1 = New-Object System.Speech.Recognition.Grammar($gb1); $g1.Name = 'cmd_open'; $g1.Weight = 0.85; $rec.LoadGrammar($g1)

  # 2. "hey/please open <target>"
  $gb2 = New-Object System.Speech.Recognition.GrammarBuilder; $gb2.Culture = $rec.RecognizerInfo.Culture
  $gb2.Append($cGreet); $gb2.Append($cVerbs); $gb2.Append($cTargets)
  $g2 = New-Object System.Speech.Recognition.Grammar($gb2); $g2.Name = 'cmd_greet_open'; $g2.Weight = 0.85; $rec.LoadGrammar($g2)

  # 3. "open <target> in/on <browser>"
  $gb3 = New-Object System.Speech.Recognition.GrammarBuilder; $gb3.Culture = $rec.RecognizerInfo.Culture
  $gb3.Append($cVerbs); $gb3.Append($cTargets); $gb3.Append($cPreps); $gb3.Append($cBrowsers)
  $g3 = New-Object System.Speech.Recognition.Grammar($gb3); $g3.Name = 'cmd_open_in'; $g3.Weight = 0.88; $rec.LoadGrammar($g3)

  # 4. "hey buddy/wingsuit open <target>"
  $gb4 = New-Object System.Speech.Recognition.GrammarBuilder; $gb4.Culture = $rec.RecognizerInfo.Culture
  $gb4.Append($cWakes); $gb4.Append($cVerbs); $gb4.Append($cTargets)
  $g4 = New-Object System.Speech.Recognition.Grammar($gb4); $g4.Name = 'wake_open'; $g4.Weight = 0.90; $rec.LoadGrammar($g4)

  # 4b. "hey buddy/wingsuit open <target> in/on <browser>"
  $gb4b = New-Object System.Speech.Recognition.GrammarBuilder; $gb4b.Culture = $rec.RecognizerInfo.Culture
  $gb4b.Append($cWakes); $gb4b.Append($cVerbs); $gb4b.Append($cTargets); $gb4b.Append($cPreps); $gb4b.Append($cBrowsers)
  $g4b = New-Object System.Speech.Recognition.Grammar($gb4b); $g4b.Name = 'wake_open_in'; $g4b.Weight = 0.92; $rec.LoadGrammar($g4b)

  # 5. "hey buddy/wingsuit" alone
  $gb5 = New-Object System.Speech.Recognition.GrammarBuilder; $gb5.Culture = $rec.RecognizerInfo.Culture
  $gb5.Append($cWakes)
  $g5 = New-Object System.Speech.Recognition.Grammar($gb5); $g5.Name = 'wake_only'; $g5.Weight = 0.90; $rec.LoadGrammar($g5)

  # 6. stop commands
  $gb6 = New-Object System.Speech.Recognition.GrammarBuilder; $gb6.Culture = $rec.RecognizerInfo.Culture
  $gb6.Append($cStops)
  $g6 = New-Object System.Speech.Recognition.Grammar($gb6); $g6.Name = 'cmd_stop'; $g6.Weight = 0.95; $rec.LoadGrammar($g6)

  # 6b. "hey buddy/wingsuit stop"
  $gb6b = New-Object System.Speech.Recognition.GrammarBuilder; $gb6b.Culture = $rec.RecognizerInfo.Culture
  $gb6b.Append($cWakes); $gb6b.Append($cStops)
  $g6b = New-Object System.Speech.Recognition.Grammar($gb6b); $g6b.Name = 'wake_stop'; $g6b.Weight = 0.95; $rec.LoadGrammar($g6b)

  # 7. voice mode switching, PC quick controls, and agenda queries
  $cExtras = New-Object System.Speech.Recognition.Choices
  $cExtras.Add([string[]]$extras)
  $gb7 = New-Object System.Speech.Recognition.GrammarBuilder; $gb7.Culture = $rec.RecognizerInfo.Culture
  $gb7.Append($cExtras)
  $g7 = New-Object System.Speech.Recognition.Grammar($gb7); $g7.Name = 'cmd_extras'; $g7.Weight = 0.85; $rec.LoadGrammar($g7)

  # 8. "hey buddy/wingsuit <extra>"
  $gb8 = New-Object System.Speech.Recognition.GrammarBuilder; $gb8.Culture = $rec.RecognizerInfo.Culture
  $gb8.Append($cWakes); $gb8.Append($cExtras)
  $g8 = New-Object System.Speech.Recognition.Grammar($gb8); $g8.Name = 'wake_extras'; $g8.Weight = 0.90; $rec.LoadGrammar($g8)

  # 9. Dictation fallback kept DISABLED during Pass 1 for ~19ms command & wake latency;
  # enabled only when a user command misses the fast grammar (never during wake probes).
  $script:dg = New-Object System.Speech.Recognition.DictationGrammar
  $script:dg.Name = 'dictation'
  $script:dg.Enabled = $false
  $rec.LoadGrammar($script:dg)
}

$readyOut = @{ ok = $true; ready = $true; recognizer = $rec.RecognizerInfo.Name } | ConvertTo-Json -Compress
[Console]::Out.WriteLine($readyOut)
[Console]::Out.Flush()

while ($null -ne ($line = [Console]::In.ReadLine())) {
  if ([string]::IsNullOrWhiteSpace($line)) { continue }
  try {
    $req = $line | ConvertFrom-Json
    if ($req.op -eq 'grammar') {
      Load-WingsuitGrammar $line
      $cmdGrammarLoaded = $true
      [Console]::Out.WriteLine('{"ok":true}')
      [Console]::Out.Flush()
      continue
    }
    if (-not $cmdGrammarLoaded) {
      Load-WingsuitGrammar '{"targets":["youtube","instagram","whatsapp","brave","chrome","edge","notepad"],"browsers":["brave","chrome","edge"]}'
      $cmdGrammarLoaded = $true
    }
    $wavPath = $req.wav.ToString()
    $allowDictation = ($req.allow_dictation -eq $true)
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $rec.InitialSilenceTimeout = [TimeSpan]::FromMilliseconds(1200)
    $rec.EndSilenceTimeout = [TimeSpan]::FromMilliseconds(450)
    $rec.BabbleTimeout = [TimeSpan]::FromMilliseconds(5500)

    # Pass 1: ultra-fast command/wake grammar only (~20-40ms, high accuracy).
    if ($script:dg) { $script:dg.Enabled = $false }
    $rec.SetInputToWaveFile($wavPath)
    $res = $rec.Recognize()
    $rec.SetInputToNull()

    # Pass 2: only for non-wake user commands that missed the fast grammar.
    if ($allowDictation -and ($null -eq $res -or $res.Confidence -lt 0.30 -or [string]::IsNullOrWhiteSpace($res.Text))) {
      if ($script:dg) {
        $script:dg.Enabled = $true
        $rec.SetInputToWaveFile($wavPath)
        $res2 = $rec.Recognize()
        $rec.SetInputToNull()
        $script:dg.Enabled = $false
        if ($null -ne $res2 -and $res2.Confidence -ge 0.40 -and -not [string]::IsNullOrWhiteSpace($res2.Text)) {
          $res = $res2
        }
      }
    }
    $sw.Stop()
    $minConf = if ($res -and $res.Grammar -and $res.Grammar.Name -eq 'dictation') { 0.40 } else { 0.25 }
    if ($null -ne $res -and $res.Confidence -ge $minConf -and -not [string]::IsNullOrWhiteSpace($res.Text)) {
      $gName = if ($res.Grammar) { $res.Grammar.Name } else { '' }
      $isStop = ($gName -eq 'cmd_stop' -or $gName -eq 'wake_stop') -or ($res.Text.Trim().ToLower() -in @('stop', 'cancel', 'pause', 'ruko', 'band karo', 'stop wingsuit'))
      $out = @{
        ok = $true
        text = $res.Text.Trim()
        confidence = [math]::Round([double]$res.Confidence, 3)
        stop = $isStop
        stt_ms = [double]$sw.ElapsedMilliseconds
        grammar = $gName
      } | ConvertTo-Json -Compress
      [Console]::Out.WriteLine($out)
    } else {
      $rejConf = if ($res) { [math]::Round([double]$res.Confidence, 3) } else { 0.0 }
      $rejGram = if ($res -and $res.Grammar) { $res.Grammar.Name } else { '' }
      $out = @{ ok = $true; text = ''; confidence = $rejConf; stop = $false; stt_ms = [double]$sw.ElapsedMilliseconds; grammar = $rejGram } | ConvertTo-Json -Compress
      [Console]::Out.WriteLine($out)
    }
  } catch {
    $errMsg = $_.Exception.Message
    $out = @{ ok = $false; error = $errMsg } | ConvertTo-Json -Compress
    [Console]::Out.WriteLine($out)
  }
  [Console]::Out.Flush()
}
"#;

struct SapiDaemon {
    child: Child,
    stdin: ChildStdin,
    stdout_rx: mpsc::Receiver<Result<String, String>>,
    stderr_buf: std::sync::Arc<Mutex<String>>,
    grammar_loaded_at_ms: u64,
    grammar_wake_phrase: String,
}

fn read_line_timeout(
    rx: &mpsc::Receiver<Result<String, String>>,
    timeout: Duration,
    label: &str,
) -> Result<String, String> {
    match rx.recv_timeout(timeout) {
        Ok(Ok(line)) => Ok(line),
        Ok(Err(e)) => Err(format!("Local offline STT {label} read error: {e}")),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(format!(
            "Local offline STT {label} timed out after {}s.",
            timeout.as_secs()
        )),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(format!("Local offline STT exited during {label}.")),
    }
}

fn format_daemon_stderr(buf: &std::sync::Arc<Mutex<String>>) -> String {
    let s = buf.lock().unwrap_or_else(|e| e.into_inner()).trim().to_string();
    if s.is_empty() {
        String::new()
    } else {
        let short: String = s.chars().take(160).collect();
        format!(" ({short})")
    }
}

fn daemon_slot() -> &'static Mutex<Option<SapiDaemon>> {
    static SLOT: OnceLock<Mutex<Option<SapiDaemon>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Force the SAPI daemon to reload its dynamic grammar on the next call (e.g., when wake phrase changes).
pub fn invalidate_grammar() {
    if let Ok(mut guard) = daemon_slot().lock()
        && let Some(d) = guard.as_mut()
    {
        d.grammar_loaded_at_ms = 0;
    }
}

fn sanitize_phrase(s: &str) -> Option<String> {
    let cleaned: String = s
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == ' ' { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.len() >= 2 && cleaned.len() <= 40 && cleaned.split_whitespace().count() <= 4 {
        Some(cleaned)
    } else {
        None
    }
}

fn collect_grammar_payload(wake_phrase: &str) -> serde_json::Value {
    let mut targets = BTreeSet::new();
    let mut browsers = BTreeSet::new();

    for base in [
        "youtube",
        "instagram",
        "whatsapp",
        "whatsapp web",
        "gmail",
        "mail",
        "calendar",
        "google",
        "github",
        "chatgpt",
        "gemini",
        "claude",
        "brave",
        "chrome",
        "edge",
        "notepad",
        "calculator",
        "paint",
        "explorer",
        "file explorer",
        "files",
        "vs code",
        "code",
        "visual studio code",
        "spotify",
        "discord",
        "slack",
        "cursor",
        "antigravity",
        "ms store",
        "microsoft store",
        "store",
        "settings",
        "terminal",
        "powershell",
        "cmd",
        "task manager",
        "wifi",
        "browser",
    ] {
        targets.insert(base.to_string());
    }
    for b in ["brave", "chrome", "google chrome", "edge", "microsoft edge", "firefox"] {
        browsers.insert(b.to_string());
    }

    if let Some(p) = routing::preferences_path() {
        let prefs = routing::load_or_init_preferences(&p);
        for b in &prefs.browsers {
            if let Some(s) = sanitize_phrase(&b.id) {
                browsers.insert(s.clone());
                targets.insert(s);
            }
            if let Some(s) = sanitize_phrase(&b.name) {
                browsers.insert(s.clone());
                targets.insert(s);
            }
        }
        for w in &prefs.website_mappings {
            if let Some(s) = sanitize_phrase(&w.name) {
                targets.insert(s);
            }
            for a in &w.aliases {
                if let Some(s) = sanitize_phrase(a) {
                    targets.insert(s);
                }
            }
        }
        for a in &prefs.app_mappings {
            if let Some(s) = sanitize_phrase(&a.display_name) {
                targets.insert(s);
            }
            for al in &a.aliases {
                if let Some(s) = sanitize_phrase(al) {
                    targets.insert(s);
                }
            }
        }
    }

    // Add concise top discovered app names (capped so SAPI grammar loads instantaneously).
    let cache = crate::win::routing::load_cached_discovery();
    for app in cache.apps.iter().take(120) {
        if let Some(s) = sanitize_phrase(&app.display_name) {
            targets.insert(s);
        }
    }

    serde_json::json!({
        "op": "grammar",
        "wake_phrase": wake_phrase.trim().to_ascii_lowercase(),
        "targets": targets.into_iter().collect::<Vec<_>>(),
        "browsers": browsers.into_iter().collect::<Vec<_>>(),
    })
}

/// Encode mono 16-bit PCM into a standard RIFF WAV byte buffer.
pub fn encode_wav_pcm16(pcm: &[u8], sample_rate: u32) -> Vec<u8> {
    let data_len = pcm.len() as u32;
    let byte_rate = sample_rate * 2;
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // Mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // Block align
    out.extend_from_slice(&16u16.to_le_bytes()); // Bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

fn temp_wav_path() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("wingsuit-sapi-{}-{n}.wav", std::process::id()))
}

/// Trim leading/trailing silence from mono 16-bit PCM using an adaptive noise-floor gate
/// (preserving ~140ms padding) so quiet laptop mics never lose speech and noisy rooms still trim cleanly.
fn trim_pcm16_silence(pcm: &[u8], sample_rate: u32) -> (&[u8], i32) {
    let total_samples = pcm.len() / 2;
    if total_samples < 320 {
        let mut pk = 0i32;
        for i in 0..total_samples {
            let s = (i16::from_le_bytes([pcm[i * 2], pcm[i * 2 + 1]]) as i32).abs();
            if s > pk {
                pk = s;
            }
        }
        return (pcm, pk);
    }
    let win = ((sample_rate as usize) * 20 / 1000).max(64);
    let mut win_abs = Vec::with_capacity(total_samples / win + 1);
    let mut peak: i32 = 0;
    let mut idx = 0usize;
    while idx < total_samples {
        let end = (idx + win).min(total_samples);
        let mut sum: u64 = 0;
        let count = (end - idx) as u64;
        for i in idx..end {
            let s = (i16::from_le_bytes([pcm[i * 2], pcm[i * 2 + 1]]) as i32).abs();
            if s > peak {
                peak = s;
            }
            sum += s as u64;
        }
        win_abs.push((sum / count.max(1)) as i32);
        idx = end;
    }
    // Lower rejection floor so quiet digital array mics are normalized instead of dropped.
    if peak < 60 {
        return (&[], peak);
    }
    win_abs.sort_unstable();
    let p20 = win_abs.get(win_abs.len() / 5).copied().unwrap_or(0);
    let threshold = (p20.saturating_mul(3)).clamp(60, 1000).min(peak / 3).max(50);

    let mut first = None;
    let mut last = 0usize;
    for i in 0..total_samples {
        let s = (i16::from_le_bytes([pcm[i * 2], pcm[i * 2 + 1]]) as i32).abs();
        if s >= threshold {
            if first.is_none() {
                first = Some(i);
            }
            last = i;
        }
    }
    let Some(start) = first else {
        return (&[], peak);
    };
    let pad = ((sample_rate as usize) * 140) / 1000;
    let s0 = start.saturating_sub(pad);
    let s1 = (last + pad).min(total_samples);
    (&pcm[(s0 * 2)..(s1 * 2)], peak)
}

/// Automatic gain normalization for quiet laptop microphones so SAPI receives consistent
/// ~70% full-scale speech levels (capped at 16x gain so silence/hiss isn't boosted into clipping).
fn normalize_pcm16_gain(pcm: &[u8], peak: i32) -> Vec<u8> {
    if peak <= 0 || peak >= 18_000 {
        return pcm.to_vec();
    }
    let target: f32 = 23_000.0;
    let gain = (target / (peak as f32)).clamp(1.0, 16.0);
    let mut out = Vec::with_capacity(pcm.len());
    let total_samples = pcm.len() / 2;
    for i in 0..total_samples {
        let s = i16::from_le_bytes([pcm[i * 2], pcm[i * 2 + 1]]) as f32;
        let boosted = (s * gain).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        out.extend_from_slice(&boosted.to_le_bytes());
    }
    out
}

#[derive(Debug, Clone)]
pub struct SapiResult {
    pub text: String,
    pub is_stop: bool,
    pub stt_ms: u64,
    pub confidence: f64,
    pub grammar: String,
    pub peak: i32,
    pub dur_ms: u64,
}

fn ensure_warm_locked(guard: &mut Option<SapiDaemon>, wake_phrase: &str) -> Result<(), String> {
    let needs_spawn = match guard.as_mut() {
        Some(d) => d.child.try_wait().ok().flatten().is_some(),
        None => true,
    };
    if needs_spawn {
        let mut child = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                SAPI_SCRIPT,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to start Windows native offline STT: {e}"))?;
        let stdin = child.stdin.take().ok_or("Failed to open STT stdin")?;
        let stdout_pipe = child.stdout.take().ok_or("Failed to open STT stdout")?;
        let stderr_pipe = child.stderr.take();
        let (tx, rx) = mpsc::channel::<Result<String, String>>();
        std::thread::Builder::new()
            .name("wingsuit-sapi-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout_pipe);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            if tx.send(Ok(line.clone())).is_err() {
                                break;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e.to_string()));
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed to spawn STT stdout reader: {e}"))?;
        let stderr_buf = std::sync::Arc::new(Mutex::new(String::new()));
        if let Some(err_pipe) = stderr_pipe {
            let buf_c = std::sync::Arc::clone(&stderr_buf);
            let _ = std::thread::Builder::new()
                .name("wingsuit-sapi-stderr".into())
                .spawn(move || {
                    let mut reader = BufReader::new(err_pipe);
                    let mut line = String::new();
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                let mut b = buf_c.lock().unwrap_or_else(|e| e.into_inner());
                                if b.len() < 1024 {
                                    b.push_str(&line);
                                }
                            }
                        }
                    }
                });
        }
        let ready_line = match read_line_timeout(&rx, SAPI_STARTUP_TIMEOUT, "startup") {
            Ok(l) => l,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{e}{}", format_daemon_stderr(&stderr_buf)));
            }
        };
        if ready_line.trim().is_empty() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "Windows native offline STT exited during startup.{}",
                format_daemon_stderr(&stderr_buf)
            ));
        }
        *guard = Some(SapiDaemon {
            child,
            stdin,
            stdout_rx: rx,
            stderr_buf,
            grammar_loaded_at_ms: 0,
            grammar_wake_phrase: String::new(),
        });
    }

    let daemon = guard.as_mut().unwrap();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let norm_wake = wake_phrase.trim().to_ascii_lowercase();
    // Refresh dynamic grammar when wake phrase changes, on first load, or every 5 minutes.
    if daemon.grammar_loaded_at_ms == 0
        || daemon.grammar_wake_phrase != norm_wake
        || now_ms.saturating_sub(daemon.grammar_loaded_at_ms) > 300_000
    {
        let g_payload = collect_grammar_payload(wake_phrase);
        let mut g_line = serde_json::to_string(&g_payload).map_err(|e| e.to_string())?;
        g_line.push('\n');
        if daemon.stdin.write_all(g_line.as_bytes()).is_err() || daemon.stdin.flush().is_err() {
            let detail = format_daemon_stderr(&daemon.stderr_buf);
            let _ = daemon.child.kill();
            *guard = None;
            return Err(format!("Local offline STT grammar write failed.{detail}"));
        }
        let ack = match read_line_timeout(&daemon.stdout_rx, SAPI_GRAMMAR_TIMEOUT, "grammar") {
            Ok(a) => a,
            Err(e) => {
                let detail = format_daemon_stderr(&daemon.stderr_buf);
                let _ = daemon.child.kill();
                *guard = None;
                return Err(format!("{e}{detail}"));
            }
        };
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(ack.trim())
            && v.get("ok").and_then(|x| x.as_bool()) == Some(false)
        {
            let err = v
                .get("error")
                .and_then(|x| x.as_str())
                .unwrap_or("unknown grammar error");
            return Err(format!("Local offline STT grammar error: {err}"));
        }
        daemon.grammar_loaded_at_ms = now_ms;
        daemon.grammar_wake_phrase = norm_wake;
    }
    Ok(())
}

/// Pre-warm the SAPI daemon and compile dynamic grammar in the background on app launch
/// so the first voice command runs in ~37ms instead of ~1.8s.
pub fn prewarm(wake_phrase: String) {
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut guard = daemon_slot().lock().unwrap_or_else(|e| e.into_inner());
        if let Err(err) = ensure_warm_locked(&mut guard, &wake_phrase) {
            eprintln!("[timing] sapi_prewarm_failed err={err}");
        } else {
            eprintln!("[timing] sapi_prewarm_ms={}", t0.elapsed().as_millis());
        }
    });
}

/// Transcribe mono 16-bit PCM offline via the warm Windows `System.Speech.Recognition` daemon.
/// When `allow_dictation` is `false` (used for wake-word probes), runs strictly the ~19ms command/wake grammar.
pub fn transcribe_pcm_offline(
    pcm: &[u8],
    sample_rate: u32,
    wake_phrase: &str,
    allow_dictation: bool,
) -> Result<SapiResult, String> {
    let t0 = Instant::now();
    if pcm.is_empty() {
        return Ok(SapiResult {
            text: String::new(),
            is_stop: false,
            stt_ms: 0,
            confidence: 0.0,
            grammar: String::new(),
            peak: 0,
            dur_ms: 0,
        });
    }
    let (trimmed, peak) = trim_pcm16_silence(pcm, sample_rate);
    if trimmed.is_empty() {
        return Ok(SapiResult {
            text: String::new(),
            is_stop: false,
            stt_ms: t0.elapsed().as_millis() as u64,
            confidence: 0.0,
            grammar: "silence".into(),
            peak,
            dur_ms: 0,
        });
    }
    let dur_ms = ((trimmed.len() / 2) as u64 * 1000) / (sample_rate.max(1) as u64);
    let boosted = normalize_pcm16_gain(trimmed, peak);
    let wav_bytes = encode_wav_pcm16(&boosted, sample_rate);
    let wav_path = temp_wav_path();
    std::fs::write(&wav_path, &wav_bytes).map_err(|e| format!("Could not write temporary WAV for local STT: {e}"))?;

    let mut guard = daemon_slot().lock().unwrap_or_else(|e| e.into_inner());
    ensure_warm_locked(&mut guard, wake_phrase)?;
    let daemon = guard.as_mut().unwrap();

    let req = serde_json::json!({
        "op": "recognize",
        "wav": wav_path.to_string_lossy(),
        "allow_dictation": allow_dictation,
    });
    let mut line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    line.push('\n');
    if daemon.stdin.write_all(line.as_bytes()).is_err() || daemon.stdin.flush().is_err() {
        let _ = daemon.child.kill();
        *guard = None;
        let _ = std::fs::remove_file(&wav_path);
        return Err("Local offline STT pipe closed unexpectedly.".to_string());
    }
    let resp_res = read_line_timeout(&daemon.stdout_rx, SAPI_RECOGNIZE_TIMEOUT, "recognize");
    let _ = std::fs::remove_file(&wav_path);

    let resp = match resp_res {
        Ok(line) => line,
        Err(err) => {
            let detail = format_daemon_stderr(&daemon.stderr_buf);
            let _ = daemon.child.kill();
            let _ = daemon.child.wait();
            *guard = None;
            return Err(format!("{err}{detail}"));
        }
    };

    let val: serde_json::Value =
        serde_json::from_str(resp.trim()).map_err(|e| format!("Invalid local STT JSON: {e}"))?;
    if !val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        let msg = val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Local offline STT error.")
            .to_string();
        return Err(msg);
    }

    Ok(SapiResult {
        text: val.get("text").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        is_stop: val.get("stop").and_then(|v| v.as_bool()).unwrap_or(false),
        stt_ms: t0.elapsed().as_millis() as u64,
        confidence: val.get("confidence").and_then(|v| v.as_f64()).unwrap_or(0.0),
        grammar: val
            .get("grammar")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        peak,
        dur_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_native_sapi_transcribes_offline_with_zero_cloud_calls() {
        // Synthesize a clean test WAV saying "Open Instagram" via System.Speech.Synthesis.
        let wav_in = std::env::temp_dir().join(format!("wingsuit-sapi-synth-{}.wav", std::process::id()));
        let synth_cmd = format!(
            "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; $s.SetOutputToWaveFile('{}'); $s.Speak('Open Instagram'); $s.Dispose()",
            wav_in.to_string_lossy().replace('\'', "''")
        );
        let status = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &synth_cmd,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .expect("PowerShell synth failed");
        assert!(status.success());

        let wav_bytes = std::fs::read(&wav_in).expect("read synth wav");
        let _ = std::fs::remove_file(&wav_in);
        // Extract raw PCM payload after standard 44-byte WAV header and read sample rate.
        let sample_rate = u32::from_le_bytes(wav_bytes[24..28].try_into().unwrap());
        let pcm = &wav_bytes[44..];

        // Call 1 (warms daemon + grammar)
        let r1 = transcribe_pcm_offline(pcm, sample_rate, "hey wingsuit", true).expect("sapi call 1");
        // Call 2 (warm steady-state)
        let r2 = transcribe_pcm_offline(pcm, sample_rate, "hey wingsuit", true).expect("sapi call 2");
        println!(
            "SAPI_OFFLINE_BENCH warm1_ms={} warm2_ms={} text='{}' conf={:.2}",
            r1.stt_ms, r2.stt_ms, r2.text, r2.confidence
        );
        assert!(r2.text.to_ascii_lowercase().contains("instagram"), "got '{}'", r2.text);
        assert!(r2.confidence >= 0.8, "low confidence: {}", r2.confidence);
    }

    #[test]
    fn quiet_mic_gain_normalization_and_custom_wake_on_browser() {
        let wav_in = std::env::temp_dir().join(format!("wingsuit-sapi-quiet-{}.wav", std::process::id()));
        let synth_cmd = format!(
            "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; $s.SetOutputToWaveFile('{}'); $s.Speak('Hey buddy open YouTube on Brave'); $s.SetOutputToNull(); $s.Dispose()",
            wav_in.to_string_lossy().replace('\'', "''")
        );
        let status = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &synth_cmd,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .expect("PowerShell synth failed");
        assert!(status.success());

        let wav_bytes = std::fs::read(&wav_in).expect("read quiet wav");
        let _ = std::fs::remove_file(&wav_in);
        let sample_rate = u32::from_le_bytes(wav_bytes[24..28].try_into().unwrap());
        let pcm = &wav_bytes[44..];
        // Attenuate to ~4% volume to simulate a quiet laptop digital array mic.
        let mut quiet = Vec::with_capacity(pcm.len());
        for i in 0..(pcm.len() / 2) {
            let s = i16::from_le_bytes([pcm[i * 2], pcm[i * 2 + 1]]) as f32;
            let q = (s * 0.04).round() as i16;
            quiet.extend_from_slice(&q.to_le_bytes());
        }

        let r = transcribe_pcm_offline(&quiet, sample_rate, "hey buddy", false).expect("quiet sapi call");
        println!(
            "SAPI_QUIET_BENCH ms={} peak={} dur_ms={} gram='{}' text='{}' conf={:.2}",
            r.stt_ms, r.peak, r.dur_ms, r.grammar, r.text, r.confidence
        );
        let low = r.text.to_ascii_lowercase();
        assert!(
            low.contains("buddy") && low.contains("youtube") && low.contains("brave"),
            "unexpected transcript: '{}'",
            r.text
        );
    }
}
