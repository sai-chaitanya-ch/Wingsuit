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

    loop {
        if is_cancelled() {
            let _ = op.Cancel();
            return Ok((Vec::new(), resolved.voice, resolved.warning));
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
    loop {
        if is_cancelled() {
            let _ = load_op.Cancel();
            return Ok((Vec::new(), resolved.voice, resolved.warning));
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

struct WinRtTtsBackend;

impl TtsBackend for WinRtTtsBackend {
    fn list_voices(&mut self) -> Result<Vec<VoiceInfo>, String> {
        list_installed_voices()
    }

    fn speak(
        &mut self,
        req: &SpeakRequest,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<(Option<String>, Option<String>, bool), String> {
        let (wav, voice, warning) = synthesize_wav(
            &req.text,
            &req.voice_id,
            &req.language_hint,
            req.rate,
            req.volume,
            is_cancelled,
        )?;
        if is_cancelled() || wav.is_empty() {
            return Ok((Some(voice.name), warning, false));
        }
        // SAFETY: `wav` lives for the entire synchronous PlaySoundW call.
        // SND_PURGE from another thread aborts playback immediately.
        let ok = unsafe {
            PlaySoundW(
                PCWSTR(wav.as_ptr() as *const u16),
                None,
                SND_MEMORY | SND_SYNC | SND_NODEFAULT,
            )
        };
        if is_cancelled() {
            return Ok((Some(voice.name), warning, false));
        }
        if !ok.as_bool() {
            return Err("Windows audio output failed while playing speech.".into());
        }
        Ok((Some(voice.name), warning, true))
    }

    fn purge(&self) {
        purge_audio();
    }
}

/// Start the process's native WinRT TTS controller.
pub fn start_controller(on_event: Arc<dyn Fn(TtsEvent) + Send + Sync>) -> TtsController {
    TtsController::start(Box::new(WinRtTtsBackend), Arc::new(purge_audio), on_event)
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
}
