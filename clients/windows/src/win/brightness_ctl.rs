//! Native Windows laptop panel brightness control via WMI (`WmiMonitorBrightness`
//! / `WmiMonitorBrightnessMethods`). Always validates numeric bounds (`0..=100`)
//! and reads back `CurrentBrightness` to verify.

use std::os::windows::process::CommandExt;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn parse_brightness_value(stdout: &str) -> Result<u8, String> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Err("Display brightness control is not supported on this monitor (no WMI backlight).".into());
    }
    let val: u32 = trimmed
        .lines()
        .find_map(|l| {
            let s = l.trim();
            if s.is_empty() { None } else { Some(s) }
        })
        .ok_or_else(|| "Could not read monitor brightness.".to_string())?
        .parse()
        .map_err(|_| format!("Unexpected brightness value: '{trimmed}'"))?;
    Ok(val.min(100) as u8)
}

fn run_ps(script: &str) -> Result<String, String> {
    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to invoke PowerShell for brightness: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "Display brightness control is unavailable on this monitor.".into()
        } else {
            format!("Brightness control failed: {stderr}")
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Read current primary internal panel brightness (`0..=100`).
pub fn get_brightness() -> Result<u8, String> {
    let script = "$b = Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightness -ErrorAction Stop | Select-Object -First 1; if ($null -eq $b) { exit 2 }; Write-Output $b.CurrentBrightness";
    let stdout = run_ps(script)?;
    parse_brightness_value(&stdout)
}

/// Set primary internal panel brightness (`0..=100`) and return verified read-back level.
pub fn set_brightness(pct: u8) -> Result<u8, String> {
    // Strictly formatted u8 integer -> zero shell/script injection surface.
    let target = pct.min(100);
    let script = format!(
        "$m = Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightnessMethods -ErrorAction Stop | Select-Object -First 1; \
         if ($null -eq $m) {{ exit 2 }}; \
         $null = Invoke-CimMethod -InputObject $m -MethodName WmiSetBrightness -Arguments @{{Timeout=1; Brightness={target}}}; \
         Start-Sleep -Milliseconds 60; \
         $b = Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightness -ErrorAction Stop | Select-Object -First 1; \
         if ($null -eq $b) {{ exit 2 }}; \
         Write-Output $b.CurrentBrightness"
    );
    let stdout = run_ps(&script)?;
    parse_brightness_value(&stdout)
}

/// Adjust brightness by signed `delta_pct` (clamped `0..=100`) and return verified level.
pub fn adjust_brightness(delta_pct: i8) -> Result<u8, String> {
    let cur = get_brightness()?;
    let next = (i16::from(cur) + i16::from(delta_pct)).clamp(0, 100) as u8;
    set_brightness(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_brightness_stdout_and_rejects_empty() {
        assert_eq!(parse_brightness_value("50\r\n").unwrap(), 50);
        assert_eq!(parse_brightness_value(" 100 ").unwrap(), 100);
        assert_eq!(parse_brightness_value("120").unwrap(), 100);
        assert!(parse_brightness_value("").is_err());
        assert!(parse_brightness_value("not-a-number").is_err());
    }
}
