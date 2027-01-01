//! Native Windows Core Audio endpoint volume & idempotent mute control
//! (`IAudioEndpointVolume`). Always reads back the hardware level/state to verify.

use std::ptr;

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};

fn with_endpoint<T>(f: impl FnOnce(&IAudioEndpointVolume) -> Result<T, String>) -> Result<T, String> {
    // SAFETY: ensures COM is initialized on the calling thread (harmless if already initialized in MTA/STA).
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("Audio enumerator unavailable: {e}"))?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| format!("No default audio output device: {e}"))?;
        let endpoint: IAudioEndpointVolume = device
            .Activate(CLSCTX_INPROC_SERVER, None)
            .map_err(|e| format!("Volume interface unavailable: {e}"))?;
        f(&endpoint)
    }
}

fn scalar_to_pct(scalar: f32) -> u8 {
    (scalar.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// Read current master volume percentage (`0..=100`) and mute state.
pub fn get_volume() -> Result<(u8, bool), String> {
    with_endpoint(|ep| unsafe {
        let scalar = ep
            .GetMasterVolumeLevelScalar()
            .map_err(|e| format!("Could not read volume: {e}"))?;
        let muted = ep
            .GetMute()
            .map_err(|e| format!("Could not read mute state: {e}"))?
            .as_bool();
        Ok((scalar_to_pct(scalar), muted))
    })
}

/// Set master volume to `pct` (`0..=100`) and return the verified read-back percentage.
pub fn set_volume(pct: u8) -> Result<u8, String> {
    let clamped = pct.min(100);
    let target = f32::from(clamped) / 100.0;
    with_endpoint(|ep| unsafe {
        ep.SetMasterVolumeLevelScalar(target, ptr::null())
            .map_err(|e| format!("Could not set volume: {e}"))?;
        let actual = ep
            .GetMasterVolumeLevelScalar()
            .map_err(|e| format!("Could not verify volume: {e}"))?;
        Ok(scalar_to_pct(actual))
    })
}

/// Adjust master volume by signed `delta_pct` (clamped `0..=100`) and return verified level.
pub fn adjust_volume(delta_pct: i8) -> Result<u8, String> {
    let (cur, _muted) = get_volume()?;
    let next = (i16::from(cur) + i16::from(delta_pct)).clamp(0, 100) as u8;
    set_volume(next)
}

/// Idempotently set mute state (`true` = muted, `false` = unmuted) and read back to verify.
pub fn set_muted(muted: bool) -> Result<bool, String> {
    with_endpoint(|ep| unsafe {
        ep.SetMute(muted, ptr::null())
            .map_err(|e| format!("Could not set mute state: {e}"))?;
        let actual = ep
            .GetMute()
            .map_err(|e| format!("Could not verify mute state: {e}"))?
            .as_bool();
        Ok(actual)
    })
}

/// Toggle mute state and return verified new mute state.
#[allow(dead_code)]
pub fn toggle_mute() -> Result<bool, String> {
    let (_vol, muted) = get_volume()?;
    set_muted(!muted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_to_pct_clamps_and_rounds() {
        assert_eq!(scalar_to_pct(-0.2), 0);
        assert_eq!(scalar_to_pct(0.0), 0);
        assert_eq!(scalar_to_pct(0.354), 35);
        assert_eq!(scalar_to_pct(0.356), 36);
        assert_eq!(scalar_to_pct(1.5), 100);
    }
}
