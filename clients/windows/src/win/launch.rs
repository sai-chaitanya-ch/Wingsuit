//! Windows application/folder/URL resolution via Registry App Paths, Start Menu shortcuts,
//! curated safe System32 utilities, and direct OS execution without shell interpolation.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW,
    RegOpenKeyExW,
};
use windows::Win32::System::Threading::GetExitCodeProcess;
use windows::Win32::UI::Shell::{
    IShellLinkW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWMINNOACTIVE;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, Interface, PCWSTR};
use wingsuit_client_core::backend::{AppOpener, OpenedTarget};
use wingsuit_client_core::consent;
use wingsuit_client_core::protocol::Mode;

use crate::launcher::{
    self, AppEntry, AppEntryKind, ResolvedOpen, SAFE_SYSTEM_APPS, is_denied_binary_or_ext, is_url_target,
    resolve_with_catalog, validate_target_syntax,
};

#[derive(Debug, Default)]
pub struct WinOpener {
    pub enabled: bool,
}

impl WinOpener {
    pub fn new(enabled: bool) -> Self {
        Self { enabled }
    }
}

impl AppOpener for WinOpener {
    fn needs_confirm(&self, target: &str) -> bool {
        // Explicit links and mail drafts confirm unless approved; resolved local desktop
        // apps prompt when global `confirm_open` is enabled in Privacy & Safety.
        is_url_target(target)
    }

    fn validate(&self, target: &str) -> Result<(), String> {
        if !self.enabled {
            return Err("bad_command: app launching is disabled in Settings > Integrations".into());
        }
        let _ = validate_target_syntax(target)?;
        Ok(())
    }

    fn open(&mut self, target: &str, mode: Mode, scope_target: Option<&str>) -> Result<OpenedTarget, String> {
        self.validate(target)?;
        if let Some(bound) = scope_target {
            if is_url_target(target) {
                return Err("off_target_app".into());
            }
            let norm = |s: &str| s.trim().to_ascii_lowercase().trim_end_matches(".exe").to_string();
            if norm(target) != norm(bound) {
                return Err("off_target_app".into());
            }
        }
        let resolved = resolve_on_windows(target)?;
        if matches!(&resolved, ResolvedOpen::Folder { .. }) && scope_target.is_some() {
            return Err("off_target_app".into());
        }
        execute_resolved(&resolved, mode == Mode::Drive)?;
        Ok(OpenedTarget {
            kind: resolved.protocol_kind(),
            app_name: resolved.display_name(),
        })
    }
}

/// Resolve an application, known folder, or URL using the live Windows catalog without launching.
pub fn resolve_on_windows(raw: &str) -> Result<ResolvedOpen, String> {
    let catalog = collect_catalog();
    let home = consent::home_dir();
    resolve_with_catalog(raw, &catalog, home.as_deref(), |p| p.is_dir())
}

/// Collect candidate apps from curated System32 utilities, Start Menu shortcuts, and Registry App Paths.
pub fn collect_catalog() -> Vec<AppEntry> {
    let mut entries = Vec::new();
    collect_safe_system_apps(&mut entries);
    for dir in start_menu_dirs() {
        scan_shortcuts(&dir, 0, &mut entries);
    }
    collect_app_paths(&mut entries);
    entries
}

fn start_menu_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData")
        && !pd.is_empty()
    {
        dirs.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(ad) = std::env::var("APPDATA")
        && !ad.is_empty()
    {
        dirs.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    dirs
}

fn scan_shortcuts(dir: &Path, depth: usize, out: &mut Vec<AppEntry>) {
    if depth > 4 || !dir.is_dir() {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for item in rd.flatten() {
        let p = item.path();
        if p.is_dir() {
            scan_shortcuts(&p, depth + 1, out);
            continue;
        }
        let is_lnk = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
        if !is_lnk {
            continue;
        }
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()).map(str::trim) else {
            continue;
        };
        if stem.is_empty() || is_denied_binary_or_ext(stem) {
            continue;
        }
        if let Some(target) = read_lnk_target(&p)
            && is_denied_binary_or_ext(&target.to_string_lossy())
        {
            continue;
        }
        let lower_stem = stem.to_ascii_lowercase();
        if lower_stem.contains("uninstall") || lower_stem.contains("readme") {
            continue;
        }
        let mut aliases = vec![stem.to_string()];
        if let Some(first_word) = stem.split_whitespace().next()
            && !first_word.is_empty()
        {
            aliases.push(first_word.to_string());
        }
        out.push(AppEntry {
            name: stem.to_string(),
            aliases,
            kind: AppEntryKind::Shortcut(p),
        });
    }
}

fn read_lnk_target(lnk: &Path) -> Option<PathBuf> {
    if let Ok(bytes) = std::fs::read(lnk)
        && let Some(p) = launcher::lnk_local_base_path(&bytes)
    {
        return Some(PathBuf::from(p));
    }
    // Check shortcut arguments via IShellLinkW so any embedded shell/script switches are also caught.
    // SAFETY: read-only COM query on an existing `.lnk` file.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        let wpath = HSTRING::from(lnk.as_os_str());
        persist.Load(&wpath, STGM_READ).ok()?;
        let mut args = [0u16; 512];
        if link.GetArguments(&mut args).is_ok() {
            let len = args.iter().position(|&c| c == 0).unwrap_or(args.len());
            let arg_s = String::from_utf16_lossy(&args[..len]).to_ascii_lowercase();
            if arg_s.contains("powershell") || arg_s.contains("cmd.exe") || arg_s.contains("mshta") {
                return Some(PathBuf::from("cmd.exe"));
            }
        }
        None
    }
}

fn collect_app_paths(out: &mut Vec<AppEntry>) {
    let subkey = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths";
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        enumerate_app_paths_hive(root, subkey, out);
    }
}

fn enumerate_app_paths_hive(root: HKEY, subkey: &str, out: &mut Vec<AppEntry>) {
    let sub_w = HSTRING::from(subkey);
    let mut hkey = HKEY::default();
    // SAFETY: read-only registry enumeration.
    if unsafe { RegOpenKeyExW(root, &sub_w, Some(0), KEY_READ, &mut hkey) }.is_err() {
        return;
    }
    let mut idx = 0u32;
    loop {
        let mut name_buf = [0u16; 260];
        let mut name_len = name_buf.len() as u32;
        let res = unsafe {
            RegEnumKeyExW(
                hkey,
                idx,
                Some(windows::core::PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        idx += 1;
        if res.is_err() {
            break;
        }
        let subname = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        if !subname.to_ascii_lowercase().ends_with(".exe") || is_denied_binary_or_ext(&subname) {
            continue;
        }
        let full_sub = format!("{subkey}\\{subname}");
        let Some(exe_raw) = read_default_reg_sz(root, &full_sub) else {
            continue;
        };
        let exe_clean = expand_env_vars(exe_raw.trim().trim_matches('"'));
        let Some(exe_path) = remap_windowsapps_alias(&subname, Path::new(&exe_clean)) else {
            continue;
        };
        if !exe_path.is_file() || is_denied_binary_or_ext(&exe_path.to_string_lossy()) {
            continue;
        }
        let stem = subname.strip_suffix(".exe").unwrap_or(&subname).to_string();
        out.push(AppEntry {
            name: stem.clone(),
            aliases: vec![subname, stem],
            kind: AppEntryKind::Executable(exe_path),
        });
    }
    unsafe {
        let _ = RegCloseKey(hkey);
    }
}

fn read_default_reg_sz(root: HKEY, subkey: &str) -> Option<String> {
    let sub_w = HSTRING::from(subkey);
    let mut buf = [0u16; 520];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: read-only RegGetValueW query for default REG_SZ value.
    let ok = unsafe {
        RegGetValueW(
            root,
            &sub_w,
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut bytes),
        )
        .is_ok()
    };
    if !ok || bytes < 2 {
        return None;
    }
    let u16_len = (bytes as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..u16_len]))
}

fn expand_env_vars(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let var = &after[..end];
            if let Ok(val) = std::env::var(var) {
                out.push_str(&val);
            } else {
                out.push('%');
                out.push_str(var);
                out.push('%');
            }
            rest = &after[end + 1..];
        } else {
            out.push('%');
            rest = after;
            break;
        }
    }
    out.push_str(rest);
    out
}

fn collect_safe_system_apps(out: &mut Vec<AppEntry>) {
    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let sys32 = PathBuf::from(sys_root).join("System32");
    for (alias, exe, display) in SAFE_SYSTEM_APPS {
        let candidate = sys32.join(exe);
        if candidate.is_file() {
            out.push(AppEntry {
                name: (*display).to_string(),
                aliases: vec![(*alias).to_string(), (*exe).to_string()],
                kind: AppEntryKind::Executable(candidate),
            });
        }
    }
}

fn execute_resolved(resolved: &ResolvedOpen, activate: bool) -> Result<(), String> {
    match resolved {
        ResolvedOpen::Executable { path, .. } => {
            if !path.is_file() || launcher::is_denied_binary_or_ext(&path.to_string_lossy()) {
                return Err("open_failed: resolved executable rejected by safety check".into());
            }
            let mut child = Command::new(path).spawn().map_err(|e| format!("open_failed: {e}"))?;
            std::thread::sleep(Duration::from_millis(120));
            if let Ok(Some(status)) = child.try_wait()
                && !status.success()
            {
                return Err(format!("open_failed: application exited with {status}"));
            }
            Ok(())
        }
        ResolvedOpen::Shortcut { path, .. } => {
            if !path.is_file() {
                return Err("open_not_found".into());
            }
            shell_execute_file(path, activate)
        }
        ResolvedOpen::Folder { path } => {
            if !path.is_dir() {
                return Err("open_not_found".into());
            }
            Command::new("explorer.exe")
                .arg(path)
                .spawn()
                .map_err(|e| format!("open_failed: {e}"))?;
            Ok(())
        }
        ResolvedOpen::Url { url, .. } => {
            let low = url.trim().to_ascii_lowercase();
            if low.starts_with("http://") || low.starts_with("https://") {
                let clean = crate::routing::sanitize_url(url).map_err(|e| format!("open_failed: {e}"))?;
                if let Some(exe) = crate::win::routing::find_default_browser_exe() {
                    Command::new(&exe)
                        .arg(&clean)
                        .spawn()
                        .map_err(|e| format!("open_failed: {e}"))?;
                    return Ok(());
                }
                return shell_execute_raw(&clean, activate);
            }
            shell_execute_raw(url, activate)
        }
    }
}

fn shell_execute_file(path: &Path, activate: bool) -> Result<(), String> {
    shell_execute_raw(&path.to_string_lossy(), activate)
}

fn shell_execute_raw(target: &str, activate: bool) -> Result<(), String> {
    let verb = HSTRING::from("open");
    let file = HSTRING::from(target);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR::null(),
        nShow: if activate {
            SW_SHOWNORMAL.0
        } else {
            SW_SHOWMINNOACTIVE.0
        },
        ..Default::default()
    };
    // SAFETY: validated local `.lnk` path or HTTP/HTTPS/mailto target, zero arbitrary parameters.
    let ok = unsafe { ShellExecuteExW(&mut sei).is_ok() };
    if !ok {
        return Err(format!("open_failed: {}", windows::core::Error::from_thread()));
    }
    if !sei.hProcess.is_invalid() {
        std::thread::sleep(Duration::from_millis(120));
        let mut code = 0u32;
        // SAFETY: checking whether launched process exited immediately with failure, then closing handle.
        unsafe {
            if GetExitCodeProcess(sei.hProcess, &mut code).is_ok() && code != STILL_ACTIVE.0 as u32 && code != 0 {
                let _ = CloseHandle(sei.hProcess);
                return Err(format!("open_failed: exited immediately with code {code}"));
            }
            let _ = CloseHandle(sei.hProcess);
        }
    }
    Ok(())
}

/// Packaged MSIX binaries inside `\Program Files\WindowsApps\<Pkg>\...` cannot be
/// reliably spawned directly via `CreateProcess`; prefer the per-user App Execution Alias
/// in `%LOCALAPPDATA%\Microsoft\WindowsApps\<exe>` when present, otherwise skip them.
fn remap_windowsapps_alias(exe_name: &str, raw_path: &Path) -> Option<PathBuf> {
    let lower = raw_path.to_string_lossy().to_ascii_lowercase();
    if lower.contains(r"\program files\windowsapps\") {
        if let Ok(lad) = std::env::var("LOCALAPPDATA")
            && !lad.is_empty()
        {
            let alias = PathBuf::from(lad).join(r"Microsoft\WindowsApps").join(exe_name);
            if alias.is_file() {
                return Some(alias);
            }
        }
        return None;
    }
    Some(raw_path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windowsapps_pkg_binary_is_not_passed_through_when_alias_missing() {
        let p = Path::new(r"C:\Program Files\WindowsApps\Microsoft.WindowsNotepad_1.0\Notepad\Notepad.exe");
        assert!(remap_windowsapps_alias("nonexistent_alias_999.exe", p).is_none());
        let win32 = Path::new(r"C:\Windows\System32\notepad.exe");
        assert_eq!(remap_windowsapps_alias("notepad.exe", win32).as_deref(), Some(win32));
    }
}
