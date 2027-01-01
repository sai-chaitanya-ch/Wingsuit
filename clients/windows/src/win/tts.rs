//! Native Windows text-to-speech using WinRT `SpeechSynthesizer` (exposes all
//! OneCore voices including regional `en-IN`/`hi-IN` packs) and `PlaySoundW`
//! (`SND_MEMORY | SND_SYNC`, hard-cancelled in <1 ms via `SND_PURGE`).

use std::sync::Arc;
use std::time::Duration;

use windows::Media::SpeechSynthesis::{SpeechSynthesizer, VoiceGender};
use windows::Storage::Streams::DataReader;
use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_PURGE, SND_SYNC};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{HSTRING, PCWSTR};

use crate::tts::{SpeakRequest, TtsBackend, TtsController, TtsEvent, VoiceInfo, clamp_rate, clamp_volume, resolve_voice};

/// Immediately stop any `PlaySoundW` audio playing in this process.
pub fn purge_audio() {
    // SAFETY: passing null sound pointer with SND_PURGE cancels in-process playback immediately.
    unsafe {
        let _ = PlaySoundW(PCWSTR::null(), None, SND_PURGE);
    }
}

/// Enumerate all OneCore voices visible to WinRT `SpeechSynthesizer`.
pub fn list_installed_voices() -> Result<Vec<VoiceInfo>, String> {
    // Ensure MTA COM/WinRT apartment on calling thread (harmless if already initialized).
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let default_id = SpeechSynthesizer::DefaultVoice()
        .ok()
        .and_then(|v| v.Id().ok())
        .map(|s| s.to_string())
        .unwrap_or_default();

    let all = SpeechSynthesizer::AllVoices()
        .map_err(|e| format!("SpeechSynthesizer::AllVoices failed: {e}"))?;
    let count = all.Size().map_err(|e| format!("AllVoices::Size failed: {e}"))?;
    let mut voices = Vec::with_capacity(count as usize);
    for i in 0..count {
        let Ok(v) = all.GetAt(i) else { continue };
        let id = v.Id().map(|s| s.to_string()).unwrap_or_default();
        let name = v.DisplayName().map(|s| s.to_string()).unwrap_or_default();
        let language = v.Language().map(|s| s.to_string()).unwrap_or_default();
        let gender = match v.Gender().ok() {
            Some(VoiceGender::Female) => "Female",
            Some(VoiceGender::Male) => "Male",
            _ => "Unknown",
        }
        .to_string();
        let is_default = !default_id.is_empty() && id == default_id;
        if !id.is_empty() && !name.is_empty() {
            voices.push(VoiceInfo {
                id,
                name,
                language,
                gender,
                is_default,
            });
        }
    }
    Ok(voices)
}

/// Synthesize `text` to an in-memory RIFF/WAVE byte buffer using WinRT `SpeechSynthesizer`.
pub fn synthesize_wav(
    text: &str,
    voice_id: &str,
    language_hint: &str,
    rate: f64,
    volume: u32,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<(Vec<u8>, VoiceInfo, Option<String>), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let voices = list_installed_voices()?;
    let resolved = resolve_voice(&voices, voice_id, language_hint)?;

    let synth = SpeechSynthesizer::new().map_err(|e| format!("SpeechSynthesizer::new failed: {e}"))?;
    if let Ok(all) = SpeechSynthesizer::AllVoices() {
        let count = all.Size().unwrap_or(0);
        for i in 0..count {
            if let Ok(v) = all.GetAt(i)
                && v.Id().is_ok_and(|id| id == resolved.voice.id.as_str())
            {
                let _ = synth.SetVoice(&v);
                break;
            }
        }
    }
    if let Ok(opts) = synth.Options() {
        let _ = opts.SetSpeakingRate(clamp_rate(rate));
        let _ = opts.SetAudioVolume(f64::from(clamp_volume(volume)) / 100.0);
    }

    let op = synth
        .SynthesizeTextToStreamAsync(&HSTRING::from(text))
        .map_err(|e| format!("SynthesizeTextToStreamAsync failed: {e}"))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);

    loop {
        if is_cancelled() {
            let _ = op.Cancel();
            return Ok((Vec::new(), resolved.voice, resolved.warning));
        }
        if std::time::Instant::now() >= deadline {
            let _ = op.Cancel();
            return Err("Speech synthesis timed out after 10s.".into());
        }
        // AsyncStatus values: 0 = Started, 1 = Completed, 2 = Canceled, 3 = Error.
        match op.Status().map(|s| s.0) {
            Ok(1) => break,
            Ok(2) => return Ok((Vec::new(), resolved.voice, resolved.warning)),
            Ok(3) => {
                let code = op.ErrorCode().map(|h| h.to_string()).unwrap_or_default();
                return Err(format!("Speech synthesis failed ({code})."));
            }
            Ok(_) => std::thread::sleep(Duration::from_millis(8)),
            Err(e) => return Err(format!("Speech synthesis status error: {e}")),
        }
    }

    if is_cancelled() {
        return Ok((Vec::new(), resolved.voice, resolved.warning));
    }

    let stream = op
        .GetResults()
        .map_err(|e| format!("GetResults failed: {e}"))?;
    let size = stream.Size().map_err(|e| format!("Stream size failed: {e}"))?;
    if size == 0 || size > 64 * 1024 * 1024 {
        return Err("Synthesized audio stream was empty or unexpectedly large.".into());
    }
    let input = stream
        .GetInputStreamAt(0)
        .map_err(|e| format!("GetInputStreamAt failed: {e}"))?;
    let reader = DataReader::CreateDataReader(&input)
        .map_err(|e| format!("DataReader::CreateDataReader failed: {e}"))?;
    let load_op = reader
        .LoadAsync(size as u32)
        .map_err(|e| format!("DataReader::LoadAsync failed: {e}"))?;
    let load_deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if is_cancelled() {
            let _ = load_op.Cancel();
            return Ok((Vec::new(), resolved.voice, resolved.warning));
        }
        if std::time::Instant::now() >= load_deadline {
            let _ = load_op.Cancel();
            return Err("Reading synthesized audio timed out after 10s.".into());
        }
        // AsyncStatus values: 0 = Started, 1 = Completed, 2 = Canceled, 3 = Error.
        match load_op.Status().map(|s| s.0) {
            Ok(1) => break,
            Ok(2) => return Ok((Vec::new(), resolved.voice, resolved.warning)),
            Ok(3) => return Err("Failed reading synthesized audio stream.".into()),
            Ok(_) => std::thread::sleep(Duration::from_millis(4)),
            Err(e) => return Err(format!("Audio read status error: {e}")),
        }
    }
    let mut buf = vec![0u8; size as usize];
    reader
        .ReadBytes(&mut buf)
        .map_err(|e| format!("DataReader::ReadBytes failed: {e}"))?;
    Ok((buf, resolved.voice, resolved.warning))
}

/// Compute a real per-frame RMS amplitude envelope (0.0..=1.0) from a 16-bit PCM RIFF/WAVE buffer.
/// Returns an empty Vec cleanly for empty, truncated, or unsupported WAV formats.
pub fn extract_wav_rms_envelope(wav: &[u8], frame_ms: u32) -> Vec<f32> {
    if wav.len() < 44 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Vec::new();
    }
    let frame_ms = frame_ms.clamp(10, 200);
    let mut pos = 12usize;
    let mut sample_rate = 0u32;
    let mut channels = 0u16;
    let mut bits_per_sample = 0u16;
    let mut audio_format = 0u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= wav.len() {
        let id = &wav[pos..pos + 4];
        let sz = u32::from_le_bytes([wav[pos + 4], wav[pos + 5], wav[pos + 6], wav[pos + 7]]) as usize;
        let start = pos + 8;
        let end = start.saturating_add(sz).min(wav.len());
        if id == b"fmt " && end - start >= 16 {
            audio_format = u16::from_le_bytes([wav[start], wav[start + 1]]);
            channels = u16::from_le_bytes([wav[start + 2], wav[start + 3]]);
            sample_rate = u32::from_le_bytes([wav[start + 4], wav[start + 5], wav[start + 6], wav[start + 7]]);
            bits_per_sample = u16::from_le_bytes([wav[start + 14], wav[start + 15]]);
        } else if id == b"data" {
            data_slice = Some(&wav[start..end]);
            break;
        }
        // RIFF chunks are word-aligned (padded to even size).
        pos = start.saturating_add(sz).saturating_add(sz & 1);
    }

    // Only parse standard uncompressed PCM16 cleanly.
    let Some(data) = data_slice else {
        return Vec::new();
    };
    if audio_format != 1 || bits_per_sample != 16 || channels == 0 || sample_rate == 0 || data.len() < 2 {
        return Vec::new();
    }

    let bytes_per_sample_frame = 2usize * usize::from(channels);
    let samples_per_window = ((sample_rate as usize) * (frame_ms as usize) / 1000).max(1);
    let bytes_per_window = (samples_per_window * bytes_per_sample_frame).max(bytes_per_sample_frame);
    let mut env = Vec::with_capacity((data.len() / bytes_per_window) + 1);

    for chunk in data.chunks(bytes_per_window) {
        let mut sum_sq = 0.0f64;
        let mut count = 0usize;
        for pair in chunk.chunks_exact(2) {
            let s = i16::from_le_bytes([pair[0], pair[1]]) as f64 / 32768.0;
            sum_sq += s * s;
            count += 1;
        }
        if count > 0 {
            let rms = (sum_sq / count as f64).sqrt() as f32;
            // Mild perceptual gain so typical speech fills 0.2..0.95 naturally without clipping.
            env.push((rms * 4.2).clamp(0.0, 1.0));
        }
    }
    env
}

struct WinRtTtsBackend {
    on_level: Option<Arc<dyn Fn(f32) + Send + Sync>>,
}

impl TtsBackend for WinRtTtsBackend {
    fn list_voices(&mut self) -> Result<Vec<VoiceInfo>, String> {
        list_installed_voices()
    }

    fn speak(
        &mut self,
        req: &SpeakRequest,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<(Option<String>, Option<String>, bool), String> {
        let emit_level = |v: f32| {
            if let Some(cb) = &self.on_level {
                cb(v);
            }
        };
        let (wav, voice, warning) = synthesize_wav(
            &req.text,
            &req.voice_id,
            &req.language_hint,
            req.rate,
            req.volume,
            is_cancelled,
        )?;
        if is_cancelled() || wav.is_empty() {
            emit_level(0.0);
            return Ok((Some(voice.name), warning, false));
        }

        // Stream real WAV PCM RMS envelope synchronized with PlaySoundW playback (~33 ms frames).
        let stop_env = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let env_handle = if let Some(cb) = self.on_level.clone() {
            let envelope = extract_wav_rms_envelope(&wav, 33);
            if !envelope.is_empty() {
                let stop_flag = Arc::clone(&stop_env);
                let started = std::time::Instant::now();
                Some(std::thread::spawn(move || {
                    for (idx, level) in envelope.into_iter().enumerate() {
                        if stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                        let target = Duration::from_millis((idx as u64) * 33);
                        let elapsed = started.elapsed();
                        if target > elapsed {
                            std::thread::sleep(target - elapsed);
                        }
                        if stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                        cb(level);
                    }
                    cb(0.0);
                }))
            } else {
                None
            }
        } else {
            None
        };

        // SAFETY: `wav` lives for the entire synchronous PlaySoundW call.
        // SND_PURGE from another thread aborts playback immediately.
        let ok = unsafe {
            PlaySoundW(
                PCWSTR(wav.as_ptr() as *const u16),
                None,
                SND_MEMORY | SND_SYNC | SND_NODEFAULT,
            )
        };
        stop_env.store(true, std::sync::atomic::Ordering::Relaxed);
        emit_level(0.0);
        if let Some(h) = env_handle {
            let _ = h.join();
        }
        if is_cancelled() {
            return Ok((Some(voice.name), warning, false));
        }
        if !ok.as_bool() {
            return Err("Windows audio output failed while playing speech.".into());
        }
        Ok((Some(voice.name), warning, true))
    }

    fn purge(&self) {
        if let Some(cb) = &self.on_level {
            cb(0.0);
        }
        purge_audio();
    }
}

/// Start the process's native WinRT TTS controller with optional real RMS amplitude callback.
pub fn start_controller_with_level(
    on_event: Arc<dyn Fn(TtsEvent) + Send + Sync>,
    on_level: Option<Arc<dyn Fn(f32) + Send + Sync>>,
) -> TtsController {
    TtsController::start(
        Box::new(WinRtTtsBackend { on_level }),
        Arc::new(purge_audio),
        on_event,
    )
}

/// Start the process's native WinRT TTS controller.
pub fn start_controller(on_event: Arc<dyn Fn(TtsEvent) + Send + Sync>) -> TtsController {
    start_controller_with_level(on_event, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winrt_enumerates_voices_and_synthesizes_valid_wav() {
        let voices = list_installed_voices().expect("enumerate OneCore voices");
        assert!(!voices.is_empty(), "expected at least one Windows OneCore voice");
        let (wav, voice, _warning) = synthesize_wav("Wingsuit voice check.", "", "en", 1.0, 80, &|| false)
            .expect("synthesize WAV");
        assert!(wav.len() > 1000, "expected real WAV bytes, got {}", wav.len());
        assert_eq!(&wav[0..4], b"RIFF", "expected RIFF header");
        assert_eq!(&wav[8..12], b"WAVE", "expected WAVE header");
        assert!(!voice.name.is_empty());
    }

    #[test]
    fn winrt_missing_hindi_voice_falls_back_with_warning() {
        let voices = list_installed_voices().expect("enumerate OneCore voices");
        let has_hi = voices
            .iter()
            .any(|v| v.language.to_ascii_lowercase().starts_with("hi"));
        let (wav, _voice, warning) = synthesize_wav("Namaste", "", "hi-Latn", 1.0, 50, &|| false)
            .expect("synthesize fallback WAV");
        assert!(!wav.is_empty());
        if !has_hi {
            assert!(
                warning.as_deref().is_some_and(|w| w.contains("Hindi")),
                "expected honest Hindi missing-voice warning, got {warning:?}"
            );
        }
    }

    #[test]
    fn winrt_cancel_before_start_returns_empty_wav() {
        let (wav, _voice, _warning) =
            synthesize_wav("Should cancel.", "", "en", 1.0, 80, &|| true).expect("cancel cleanly");
        assert!(wav.is_empty());
    }

    #[test]
    fn wav_rms_envelope_handles_empty_silence_tone_and_real_winrt_wav() {
        assert!(extract_wav_rms_envelope(&[], 33).is_empty());
        assert!(extract_wav_rms_envelope(b"RIFF1234WAVE", 33).is_empty());

        let make_pcm16_wav = |samples: &[i16], rate: u32| -> Vec<u8> {
            let data_len = (samples.len() * 2) as u32;
            let mut out = Vec::with_capacity(44 + data_len as usize);
            out.extend_from_slice(b"RIFF");
            out.extend_from_slice(&(36 + data_len).to_le_bytes());
            out.extend_from_slice(b"WAVEfmt ");
            out.extend_from_slice(&16u32.to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes()); // PCM
            out.extend_from_slice(&1u16.to_le_bytes()); // mono
            out.extend_from_slice(&rate.to_le_bytes());
            out.extend_from_slice(&(rate * 2).to_le_bytes());
            out.extend_from_slice(&2u16.to_le_bytes());
            out.extend_from_slice(&16u16.to_le_bytes());
            out.extend_from_slice(b"data");
            out.extend_from_slice(&data_len.to_le_bytes());
            for s in samples {
                out.extend_from_slice(&s.to_le_bytes());
            }
            out
        };

        let silence = make_pcm16_wav(&vec![0i16; 3200], 16000);
        let sil_env = extract_wav_rms_envelope(&silence, 33);
        assert!(!sil_env.is_empty() && sil_env.iter().all(|&v| v == 0.0));

        let tone: Vec<i16> = (0..3200)
            .map(|i| ((i as f32 * 0.2).sin() * 12000.0) as i16)
            .collect();
        let tone_env = extract_wav_rms_envelope(&make_pcm16_wav(&tone, 16000), 33);
        assert!(tone_env.iter().any(|&v| v > 0.3), "expected real tone RMS > 0.3, got {tone_env:?}");

        let (wav, _, _) = synthesize_wav("Hello Wingsuit", "", "en", 1.0, 90, &|| false)
            .expect("synthesize WAV");
        let real_env = extract_wav_rms_envelope(&wav, 33);
        assert!(!real_env.is_empty(), "expected non-empty RMS envelope from real WinRT WAV");
        assert!(
            real_env.iter().copied().fold(0.0f32, f32::max) > 0.05,
            "expected audible speech peak in WinRT WAV envelope"
        );
    }
}
