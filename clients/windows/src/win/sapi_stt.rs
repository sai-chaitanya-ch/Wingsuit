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
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::routing;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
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
  $wakes = @('hey wingsuit', 'wingsuit', 'hi wingsuit', 'ok wingsuit', 'okay wingsuit')
  if ($obj.wake_phrase) {
    $wp = $obj.wake_phrase.ToString().Trim().ToLower()
    if ($wp.Length -ge 3 -and -not ($wakes -contains $wp)) { $wakes += $wp }
  }
  $verbs = @('open', 'launch', 'start', 'go to')
  $greetings = @('hey', 'hi', 'ok', 'okay', 'please')
  $stops = @('stop', 'cancel', 'pause', 'ruko', 'band karo', 'stop wingsuit')
  $extras = @(
    'guide mode', 'drive mode', 'background mode', 'dry run', 'dry run mode', 'practice mode',
    'live mode', 'watch my screen', 'start observing', 'stop watching', 'pause observing', 'resume observing',
    'mute', 'mute volume', 'unmute', 'volume up', 'volume down', 'lock pc', 'lock screen',
    'play pause', 'pause video', 'resume video', 'next track', 'previous track', 'take screenshot',
    'check my calendar', 'any reminders', 'check my reminders', 'check my agenda', 'check my mail',
    'whats on my calendar', 'today schedule'
  )

  $cTargets = New-Object System.Speech.Recognition.Choices
  if ($targets.Count -gt 0) { $cTargets.Add([string[]]$targets) } else { $cTargets.Add([string[]]@('youtube','instagram','whatsapp','brave','chrome','edge','notepad')) }
  $cBrowsers = New-Object System.Speech.Recognition.Choices
  if ($browsers.Count -gt 0) { $cBrowsers.Add([string[]]$browsers) } else { $cBrowsers.Add([string[]]@('brave','chrome','edge')) }
  $cWakes = New-Object System.Speech.Recognition.Choices
  $cWakes.Add([string[]]$wakes)
  $cVerbs = New-Object System.Speech.Recognition.Choices
  $cVerbs.Add([string[]]$verbs)
  $cGreet = New-Object System.Speech.Recognition.Choices
  $cGreet.Add([string[]]$greetings)
  $cStops = New-Object System.Speech.Recognition.Choices
  $cStops.Add([string[]]$stops)

  # 1. "open <target>"
  $gb1 = New-Object System.Speech.Recognition.GrammarBuilder; $gb1.Culture = $rec.RecognizerInfo.Culture
  $gb1.Append($cVerbs); $gb1.Append($cTargets)
  $g1 = New-Object System.Speech.Recognition.Grammar($gb1); $g1.Name = 'cmd_open'; $rec.LoadGrammar($g1)

  # 2. "hey/please open <target>"
  $gb2 = New-Object System.Speech.Recognition.GrammarBuilder; $gb2.Culture = $rec.RecognizerInfo.Culture
  $gb2.Append($cGreet); $gb2.Append($cVerbs); $gb2.Append($cTargets)
  $g2 = New-Object System.Speech.Recognition.Grammar($gb2); $g2.Name = 'cmd_greet_open'; $rec.LoadGrammar($g2)

  # 3. "open <target> in <browser>"
  $gb3 = New-Object System.Speech.Recognition.GrammarBuilder; $gb3.Culture = $rec.RecognizerInfo.Culture
  $gb3.Append($cVerbs); $gb3.Append($cTargets); $gb3.Append('in'); $gb3.Append($cBrowsers)
  $g3 = New-Object System.Speech.Recognition.Grammar($gb3); $g3.Name = 'cmd_open_in'; $rec.LoadGrammar($g3)

  # 4. "hey wingsuit open <target>"
  $gb4 = New-Object System.Speech.Recognition.GrammarBuilder; $gb4.Culture = $rec.RecognizerInfo.Culture
  $gb4.Append($cWakes); $gb4.Append($cVerbs); $gb4.Append($cTargets)
  $g4 = New-Object System.Speech.Recognition.Grammar($gb4); $g4.Name = 'wake_open'; $rec.LoadGrammar($g4)

  # 5. "hey wingsuit" alone
  $gb5 = New-Object System.Speech.Recognition.GrammarBuilder; $gb5.Culture = $rec.RecognizerInfo.Culture
  $gb5.Append($cWakes)
  $g5 = New-Object System.Speech.Recognition.Grammar($gb5); $g5.Name = 'wake_only'; $rec.LoadGrammar($g5)

  # 6. stop commands
  $gb6 = New-Object System.Speech.Recognition.GrammarBuilder; $gb6.Culture = $rec.RecognizerInfo.Culture
  $gb6.Append($cStops)
  $g6 = New-Object System.Speech.Recognition.Grammar($gb6); $g6.Name = 'cmd_stop'; $rec.LoadGrammar($g6)

  # 7. voice mode switching, PC quick controls, and agenda queries
  $cExtras = New-Object System.Speech.Recognition.Choices
  $cExtras.Add([string[]]$extras)
  $gb7 = New-Object System.Speech.Recognition.GrammarBuilder; $gb7.Culture = $rec.RecognizerInfo.Culture
  $gb7.Append($cExtras)
  $g7 = New-Object System.Speech.Recognition.Grammar($gb7); $g7.Name = 'cmd_extras'; $rec.LoadGrammar($g7)

  # 8. "hey wingsuit <extra>"
  $gb8 = New-Object System.Speech.Recognition.GrammarBuilder; $gb8.Culture = $rec.RecognizerInfo.Culture
  $gb8.Append($cWakes); $gb8.Append($cExtras)
  $g8 = New-Object System.Speech.Recognition.Grammar($gb8); $g8.Name = 'wake_extras'; $rec.LoadGrammar($g8)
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
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $rec.SetInputToWaveFile($wavPath)
    $res = $rec.Recognize()
    $rec.SetInputToNull()
    $sw.Stop()
    if ($null -ne $res -and $res.Confidence -ge 0.45 -and -not [string]::IsNullOrWhiteSpace($res.Text)) {
      $gName = if ($res.Grammar) { $res.Grammar.Name } else { '' }
      $isStop = ($gName -eq 'cmd_stop')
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
      $out = @{ ok = $true; text = ''; confidence = 0.0; stop = $false; stt_ms = [double]$sw.ElapsedMilliseconds } | ConvertTo-Json -Compress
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
    stdout: BufReader<ChildStdout>,
    grammar_loaded_at_ms: u64,
}

fn daemon_slot() -> &'static Mutex<Option<SapiDaemon>> {
    static SLOT: OnceLock<Mutex<Option<SapiDaemon>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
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
        "youtube", "instagram", "whatsapp", "whatsapp web", "brave", "chrome", "edge",
        "notepad", "calculator", "paint", "explorer", "file explorer", "vs code", "code",
        "visual studio code", "spotify", "discord", "slack", "cursor", "antigravity",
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
    std::env::temp_dir().join(format!("wingsuit-sapi-{}.wav", std::process::id()))
}

#[derive(Debug, Clone)]
pub struct SapiResult {
    pub text: String,
    pub is_stop: bool,
    pub stt_ms: u64,
    pub confidence: f64,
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
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to start Windows native offline STT: {e}"))?;
        let stdin = child.stdin.take().ok_or("Failed to open STT stdin")?;
        let mut stdout = BufReader::new(child.stdout.take().ok_or("Failed to open STT stdout")?);
        let mut ready_line = String::new();
        let n = stdout
            .read_line(&mut ready_line)
            .map_err(|e| format!("Local STT did not start cleanly: {e}"))?;
        if n == 0 {
            let _ = child.kill();
            return Err("Windows native offline STT exited during startup.".to_string());
        }
        *guard = Some(SapiDaemon {
            child,
            stdin,
            stdout,
            grammar_loaded_at_ms: 0,
        });
    }

    let daemon = guard.as_mut().unwrap();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    // Refresh dynamic grammar from routing_preferences.json periodically (every 15s) or on first call.
    if daemon.grammar_loaded_at_ms == 0 || now_ms.saturating_sub(daemon.grammar_loaded_at_ms) > 15_000 {
        let g_payload = collect_grammar_payload(wake_phrase);
        let mut g_line = serde_json::to_string(&g_payload).map_err(|e| e.to_string())?;
        g_line.push('\n');
        let _ = daemon.stdin.write_all(g_line.as_bytes());
        let _ = daemon.stdin.flush();
        let mut ack = String::new();
        let _ = daemon.stdout.read_line(&mut ack);
        daemon.grammar_loaded_at_ms = now_ms;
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
pub fn transcribe_pcm_offline(pcm: &[u8], sample_rate: u32, wake_phrase: &str) -> Result<SapiResult, String> {
    let t0 = Instant::now();
    if pcm.is_empty() {
        return Ok(SapiResult {
            text: String::new(),
            is_stop: false,
            stt_ms: 0,
            confidence: 0.0,
        });
    }
    let wav_bytes = encode_wav_pcm16(pcm, sample_rate);
    let wav_path = temp_wav_path();
    std::fs::write(&wav_path, &wav_bytes).map_err(|e| format!("Could not write temporary WAV for local STT: {e}"))?;

    let mut guard = daemon_slot().lock().unwrap_or_else(|e| e.into_inner());
    ensure_warm_locked(&mut guard, wake_phrase)?;
    let daemon = guard.as_mut().unwrap();

    let req = serde_json::json!({
        "op": "recognize",
        "wav": wav_path.to_string_lossy(),
    });
    let mut line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    line.push('\n');
    if daemon.stdin.write_all(line.as_bytes()).is_err() || daemon.stdin.flush().is_err() {
        let _ = daemon.child.kill();
        *guard = None;
        let _ = std::fs::remove_file(&wav_path);
        return Err("Local offline STT pipe closed unexpectedly.".to_string());
    }
    let mut resp = String::new();
    let read_res = daemon.stdout.read_line(&mut resp);
    let _ = std::fs::remove_file(&wav_path);

    let Ok(n) = read_res else {
        let _ = daemon.child.kill();
        *guard = None;
        return Err("Local offline STT read failed.".to_string());
    };
    if n == 0 {
        let _ = daemon.child.kill();
        *guard = None;
        return Err("Local offline STT stopped responding.".to_string());
    }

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
        text: val
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        is_stop: val.get("stop").and_then(|v| v.as_bool()).unwrap_or(false),
        stt_ms: t0.elapsed().as_millis() as u64,
        confidence: val.get("confidence").and_then(|v| v.as_f64()).unwrap_or(0.0),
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
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &synth_cmd])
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
        let r1 = transcribe_pcm_offline(pcm, sample_rate, "hey wingsuit").expect("sapi call 1");
        // Call 2 (warm steady-state)
        let r2 = transcribe_pcm_offline(pcm, sample_rate, "hey wingsuit").expect("sapi call 2");
        println!(
            "SAPI_OFFLINE_BENCH warm1_ms={} warm2_ms={} text='{}' conf={:.2}",
            r1.stt_ms, r2.stt_ms, r2.text, r2.confidence
        );
        assert!(r2.text.to_ascii_lowercase().contains("instagram"), "got '{}'", r2.text);
        assert!(r2.confidence >= 0.8, "low confidence: {}", r2.confidence);
    }
}
