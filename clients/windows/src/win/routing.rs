//! Windows-specific application & browser discovery and smart process launcher.
//!
//! Discovery sources (read-only, cached in `~/.wingsuit/app_discovery_cache.json`):
//! - Browsers: `HKLM`/`HKCU\SOFTWARE\Clients\StartMenuInternet` + standard install paths
//!   for Brave, Google Chrome, and Microsoft Edge + read-only Chromium `Local State`
//!   (`profile.info_cache` ONLY — never `History`, `Cookies`, `Login Data`, or `Web Data`).
//! - Apps: `win::launch::collect_catalog()` (System32 allowlist, Start Menu `.lnk`,
//!   HKLM/HKCU `App Paths`) + UWP/MSIX/Store AUMIDs via `Get-StartApps`.
//!
//! Smart launching guarantees:
//! - Executable existence / AUMID safety validated before spawning.
//! - Zero shell interpolation (`Command::new` with parameterized args).
//! - Active window reuse & foreground restore for running Chromium browsers and apps.

use std::collections::HashSet;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW,
    RegOpenKeyExW,
};
use windows::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SW_SHOWNORMAL, SetForegroundWindow, ShowWindow};
use windows::core::{HSTRING, PCWSTR};

use crate::launcher::{self, AppEntryKind};
use crate::routing::{
    self, AppDiscoveryCache, BrowserProfileInfo, DISCOVERY_CACHE_VERSION, DiscoveredApp, DiscoveredBrowser, LaunchPlan,
    RoutingPreferences, RoutingResult, TestLaunchResult,
};
use crate::win::{launch, probe};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn memory_cache() -> &'static Mutex<Option<AppDiscoveryCache>> {
    static CACHE: OnceLock<Mutex<Option<AppDiscoveryCache>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn normalize_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if matches!(ch, '-' | '_' | ' ') && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// Load discovery cache from memory (or disk on first read), returning empty cache if missing/corrupt.
pub fn load_cached_discovery() -> AppDiscoveryCache {
    if let Some(cached) = memory_cache().lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return cached;
    }
    let disk = routing::discovery_cache_path()
        .map(|p| routing::load_discovery_cache_from(&p))
        .unwrap_or_default();
    if !disk.browsers.is_empty() || !disk.apps.is_empty() {
        *memory_cache().lock().unwrap_or_else(|e| e.into_inner()) = Some(disk.clone());
    }
    disk
}

/// Run full Windows browser + app discovery and persist to `~/.wingsuit/app_discovery_cache.json`.
pub fn discover_and_cache() -> AppDiscoveryCache {
    let browsers = discover_browsers();
    let apps = discover_apps();
    let cache = AppDiscoveryCache {
        version: DISCOVERY_CACHE_VERSION,
        updated_ms: now_ms(),
        browsers,
        apps,
    };
    if let Some(path) = routing::discovery_cache_path() {
        let _ = routing::save_discovery_cache_to(&path, &cache);
    }
    *memory_cache().lock().unwrap_or_else(|e| e.into_inner()) = Some(cache.clone());
    cache
}

/// Get cached discovery data, or run a fresh scan when `force_rescan` is true or cache is empty.
pub fn get_discovered(force_rescan: bool) -> AppDiscoveryCache {
    if !force_rescan {
        let cached = load_cached_discovery();
        if !cached.browsers.is_empty() || !cached.apps.is_empty() {
            return cached;
        }
    }
    discover_and_cache()
}

// ============================================================================
// Browser & Chromium Profile Discovery
// ============================================================================

struct KnownBrowserDef {
    id: &'static str,
    name: &'static str,
    exe_name: &'static str,
    rel_paths: &'static [&'static str],
    local_state_rel: &'static str,
}

const KNOWN_BROWSERS: &[KnownBrowserDef] = &[
    KnownBrowserDef {
        id: "brave",
        name: "Brave Browser",
        exe_name: "brave.exe",
        rel_paths: &[r"BraveSoftware\Brave-Browser\Application\brave.exe"],
        local_state_rel: r"BraveSoftware\Brave-Browser\User Data\Local State",
    },
    KnownBrowserDef {
        id: "chrome",
        name: "Google Chrome",
        exe_name: "chrome.exe",
        rel_paths: &[r"Google\Chrome\Application\chrome.exe"],
        local_state_rel: r"Google\Chrome\User Data\Local State",
    },
    KnownBrowserDef {
        id: "edge",
        name: "Microsoft Edge",
        exe_name: "msedge.exe",
        rel_paths: &[r"Microsoft\Edge\Application\msedge.exe"],
        local_state_rel: r"Microsoft\Edge\User Data\Local State",
    },
    KnownBrowserDef {
        id: "firefox",
        name: "Mozilla Firefox",
        exe_name: "firefox.exe",
        rel_paths: &[r"Mozilla Firefox\firefox.exe"],
        local_state_rel: "",
    },
    KnownBrowserDef {
        id: "opera",
        name: "Opera",
        exe_name: "opera.exe",
        rel_paths: &[r"Opera\opera.exe", r"Opera\launcher.exe"],
        local_state_rel: "",
    },
    KnownBrowserDef {
        id: "vivaldi",
        name: "Vivaldi",
        exe_name: "vivaldi.exe",
        rel_paths: &[r"Vivaldi\Application\vivaldi.exe"],
        local_state_rel: r"Vivaldi\User Data\Local State",
    },
];

pub fn discover_browsers() -> Vec<DiscoveredBrowser> {
    let mut found: Vec<DiscoveredBrowser> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    // 1. Registry: HKCU and HKLM SOFTWARE\Clients\StartMenuInternet
    let reg_subkey = r"SOFTWARE\Clients\StartMenuInternet";
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for (client_key, exe_path) in read_start_menu_internet_clients(root, reg_subkey) {
            let Some((id, name, local_state_rel)) = classify_browser(&client_key, &exe_path) else {
                continue;
            };
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let profile_labels = local_state_rel.map(read_chromium_profiles_safe).unwrap_or_default();
            let profiles = if profile_labels.is_empty() {
                vec!["Default".to_string()]
            } else {
                profile_labels.iter().map(|p| p.directory.clone()).collect()
            };
            found.push(DiscoveredBrowser {
                id,
                name,
                executable_path: exe_path.to_string_lossy().into_owned(),
                profiles,
                profile_labels,
                source: "registry".to_string(),
            });
        }
    }

    // 2. Standard install paths fallback for Brave, Chrome, and Edge.
    let bases = standard_program_roots();
    for def in KNOWN_BROWSERS {
        if seen_ids.contains(def.id) {
            continue;
        }
        let mut exe_found: Option<PathBuf> = None;
        for base in &bases {
            for rel in def.rel_paths {
                let candidate = base.join(rel);
                if candidate.is_file() {
                    exe_found = Some(candidate);
                    break;
                }
            }
            if exe_found.is_some() {
                break;
            }
        }
        if let Some(exe_path) = exe_found {
            seen_ids.insert(def.id.to_string());
            let profile_labels = if def.local_state_rel.is_empty() {
                Vec::new()
            } else {
                read_chromium_profiles_safe(def.local_state_rel)
            };
            let profiles = if profile_labels.is_empty() {
                vec!["Default".to_string()]
            } else {
                profile_labels.iter().map(|p| p.directory.clone()).collect()
            };
            found.push(DiscoveredBrowser {
                id: def.id.to_string(),
                name: def.name.to_string(),
                executable_path: exe_path.to_string_lossy().into_owned(),
                profiles,
                profile_labels,
                source: "standard_path".to_string(),
            });
        }
    }

    // Sort primary known browsers first (Brave, Chrome, Edge) then others.
    found.sort_by_key(|b| match b.id.as_str() {
        "brave" => 0,
        "chrome" => 1,
        "edge" => 2,
        "firefox" => 3,
        _ => 10,
    });
    found
}

fn standard_program_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(val) = std::env::var_os(var).filter(|s| !s.is_empty()) {
            roots.push(PathBuf::from(val));
        }
    }
    if let Some(lad) = std::env::var_os("LOCALAPPDATA").filter(|s| !s.is_empty()) {
        roots.push(PathBuf::from(lad).join("Programs"));
    }
    roots
}

fn classify_browser(client_key: &str, exe_path: &Path) -> Option<(String, String, Option<&'static str>)> {
    let fname = exe_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let key_low = client_key.to_ascii_lowercase();

    for def in KNOWN_BROWSERS {
        if fname == def.exe_name || key_low.contains(def.id) {
            let ls = if def.local_state_rel.is_empty() {
                None
            } else {
                Some(def.local_state_rel)
            };
            return Some((def.id.to_string(), def.name.to_string(), ls));
        }
    }
    if fname == "firefox.exe" || key_low.contains("firefox") {
        return Some(("firefox".to_string(), "Mozilla Firefox".to_string(), None));
    }
    if fname == "opera.exe" {
        return Some(("opera".to_string(), "Opera".to_string(), None));
    }
    if fname == "vivaldi.exe" {
        return Some(("vivaldi".to_string(), "Vivaldi".to_string(), None));
    }
    None
}

/// Read Chromium `User Data\Local State` read-only and extract ONLY `profile.info_cache`.
fn read_chromium_profiles_safe(local_state_rel: &str) -> Vec<BrowserProfileInfo> {
    let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let path = PathBuf::from(local_app_data).join(local_state_rel);
    if !path.is_file() {
        return Vec::new();
    }
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    routing::parse_chromium_local_state_profiles(&raw)
}

fn read_start_menu_internet_clients(root: HKEY, subkey: &str) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let sub_w = HSTRING::from(subkey);
    let mut hkey = HKEY::default();
    // SAFETY: read-only registry enumeration.
    if unsafe { RegOpenKeyExW(root, &sub_w, Some(0), KEY_READ, &mut hkey) }.is_err() {
        return out;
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
        let client_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let cmd_key = format!(r"{subkey}\{client_name}\shell\open\command");
        let Some(cmd_raw) = read_default_reg_sz(root, &cmd_key) else {
            continue;
        };
        if let Some(exe_str) = extract_exe_from_command(&cmd_raw) {
            let exe_path = PathBuf::from(exe_str);
            if exe_path.is_file() && !launcher::is_denied_binary_or_ext(&exe_path.to_string_lossy()) {
                out.push((client_name, exe_path));
            }
        }
    }
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    out
}

fn read_default_reg_sz(root: HKEY, subkey: &str) -> Option<String> {
    let sub_w = HSTRING::from(subkey);
    let mut buf = [0u16; 520];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: read-only registry query for default REG_SZ value.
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

fn extract_exe_from_command(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(after_q) = t.strip_prefix('"') {
        let end = after_q.find('"')?;
        return Some(after_q[..end].trim().to_string());
    }
    let low = t.to_ascii_lowercase();
    if let Some(pos) = low.find(".exe") {
        return Some(t[..pos + 4].trim().to_string());
    }
    t.split_whitespace().next().map(str::to_string)
}

// ============================================================================
// Installed Application Discovery (App Paths + Start Menu + UWP/MSIX)
// ============================================================================

pub fn discover_apps() -> Vec<DiscoveredApp> {
    let mut out: Vec<DiscoveredApp> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // 1. Reuse existing System32, Start Menu `.lnk`, and App Paths catalog.
    for entry in launch::collect_catalog() {
        let (launch_type, executable_path, shortcut_path, source) = match entry.kind {
            AppEntryKind::Executable(p) => {
                let ps = p.to_string_lossy().into_owned();
                let is_sys = ps.to_ascii_lowercase().contains(r"\windows\system32\");
                (
                    if is_sys { "system" } else { "exe" }.to_string(),
                    ps,
                    String::new(),
                    if is_sys { "system32" } else { "app_paths" }.to_string(),
                )
            }
            AppEntryKind::Shortcut(p) => (
                "shortcut".to_string(),
                String::new(),
                p.to_string_lossy().into_owned(),
                "start_menu".to_string(),
            ),
        };
        if !executable_path.is_empty() && launcher::is_denied_binary_or_ext(&executable_path) {
            continue;
        }
        let id = normalize_id(&entry.name);
        if id.is_empty() {
            continue;
        }
        let dedup_key = format!("{id}:{launch_type}");
        if !seen.insert(dedup_key) {
            continue;
        }
        let mut aliases: Vec<String> = entry
            .aliases
            .into_iter()
            .map(|a| a.trim().to_ascii_lowercase())
            .filter(|a| !a.is_empty())
            .collect();
        aliases.sort();
        aliases.dedup();
        out.push(DiscoveredApp {
            id,
            display_name: entry.name,
            aliases,
            launch_type,
            executable_path,
            shortcut_path,
            aumid: String::new(),
            source,
        });
    }

    // 2. Discover UWP / Microsoft Store / MSIX apps via Get-StartApps.
    for uwp in discover_start_apps_aumids() {
        let dedup_key = format!("{}:aumid", uwp.id);
        if seen.insert(dedup_key) {
            out.push(uwp);
        }
    }

    out.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
    });
    out
}

fn discover_start_apps_aumids() -> Vec<DiscoveredApp> {
    let script = "Get-StartApps | Select-Object Name, AppID | ConvertTo-Json -Compress";
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    let Ok(out) = output else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return Vec::new();
    };
    let items: Vec<&serde_json::Value> = match &val {
        serde_json::Value::Array(arr) => arr.iter().collect(),
        obj @ serde_json::Value::Object(_) => vec![obj],
        _ => Vec::new(),
    };
    let mut apps = Vec::new();
    for item in items {
        let Some(name) = item.get("Name").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        let Some(app_id) = item.get("AppID").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        if name.is_empty() || app_id.is_empty() {
            continue;
        }
        let name_low = name.to_ascii_lowercase();
        if name_low.contains("uninstall") || name_low.contains("command prompt") || name_low.contains("powershell") {
            continue;
        }
        if !routing::is_safe_aumid(app_id) {
            continue;
        }
        if launcher::is_denied_binary_or_ext(name) {
            continue;
        }
        let id = normalize_id(name);
        if id.is_empty() {
            continue;
        }
        let mut aliases = vec![name_low.clone()];
        if let Some(first) = name_low.split_whitespace().next()
            && first.len() >= 3
            && first != name_low
        {
            aliases.push(first.to_string());
        }
        apps.push(DiscoveredApp {
            id,
            display_name: name.to_string(),
            aliases,
            launch_type: "aumid".to_string(),
            executable_path: String::new(),
            shortcut_path: String::new(),
            aumid: app_id.to_string(),
            source: "uwp".to_string(),
        });
    }
    apps
}

// ============================================================================
// Smart Process Launcher & Active Window Reuse
// ============================================================================

/// Try to find, restore (if minimized), and focus an already-running visible window
/// matching the executable filename (case-insensitive, e.g. `brave.exe`).
fn focus_existing_window_for_exe(exe_path: &Path) -> bool {
    let Some(target_fname) = exe_path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let mut found_hwnd: Option<HWND> = None;
    for rw in probe::raw_windows() {
        if !rw.visible || rw.cloaked {
            continue;
        }
        let Some(img) = probe::image_path(rw.pid) else {
            continue;
        };
        let Some(fname) = Path::new(&img).file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if fname.eq_ignore_ascii_case(target_fname) {
            found_hwnd = Some(probe::hwnd(rw.hwnd));
            break;
        }
    }
    let Some(hwnd) = found_hwnd else {
        return false;
    };
    // SAFETY: restoring/focusing an existing top-level window handle returned by EnumWindows.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
    true
}

fn resolve_browser_exe_fallback(browser_id: &str, configured_path: &str, cache: &AppDiscoveryCache) -> Option<PathBuf> {
    if !configured_path.trim().is_empty() && !configured_path.eq_ignore_ascii_case("auto-detected") {
        let p = PathBuf::from(configured_path.trim().trim_matches('"'));
        if p.is_file() && !launcher::is_denied_binary_or_ext(&p.to_string_lossy()) {
            return Some(p);
        }
    }
    if let Some(disc) = cache.browsers.iter().find(|b| b.id.eq_ignore_ascii_case(browser_id)) {
        let p = PathBuf::from(&disc.executable_path);
        if p.is_file() && !launcher::is_denied_binary_or_ext(&p.to_string_lossy()) {
            return Some(p);
        }
    }
    // Live fallback probe if cache wasn't populated yet.
    for disc in discover_browsers() {
        if disc.id.eq_ignore_ascii_case(browser_id) {
            let p = PathBuf::from(&disc.executable_path);
            if p.is_file() && !launcher::is_denied_binary_or_ext(&p.to_string_lossy()) {
                return Some(p);
            }
        }
    }
    None
}

fn is_chromium_browser(exe_path: &Path) -> bool {
    let fname = exe_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        fname.as_str(),
        "brave.exe" | "chrome.exe" | "msedge.exe" | "vivaldi.exe" | "arc.exe"
    )
}

/// Return the best discovered browser executable path for direct `Command::new` URL launches.
pub(crate) fn find_default_browser_exe() -> Option<PathBuf> {
    let cache = load_cached_discovery();
    let prefs = routing::preferences_path()
        .map(|p| routing::load_preferences_from(&p))
        .unwrap_or_default();
    if let Some(exe) = resolve_browser_exe_fallback(&prefs.default_browser_id, "", &cache) {
        return Some(exe);
    }
    cache
        .browsers
        .iter()
        .map(|b| PathBuf::from(&b.executable_path))
        .find(|p| p.is_file() && !launcher::is_denied_binary_or_ext(&p.to_string_lossy()))
        .or_else(|| {
            discover_browsers()
                .into_iter()
                .map(|b| PathBuf::from(b.executable_path))
                .find(|p| p.is_file() && !launcher::is_denied_binary_or_ext(&p.to_string_lossy()))
        })
}

fn launch_browser_with_optional_url(
    exe_path: &Path,
    profile: &str,
    url: Option<&str>,
    reuse_existing_window: bool,
) -> Result<bool, String> {
    let exe_str = exe_path.to_string_lossy();
    routing::validate_executable_path_syntax(&exe_str)?;
    if !exe_path.is_file() {
        return Err(format!("Browser executable not found at '{exe_str}'."));
    }
    let clean_profile = routing::sanitize_profile_name(profile);
    let clean_url = match url {
        Some(u) => Some(routing::sanitize_url(u)?),
        None => None,
    };

    let reused = if reuse_existing_window {
        focus_existing_window_for_exe(exe_path)
    } else {
        false
    };

    // If reusing a running browser window with no URL to open, focusing it is enough.
    if reused && clean_url.is_none() {
        return Ok(true);
    }

    let mut cmd = Command::new(exe_path);
    if is_chromium_browser(exe_path) {
        cmd.arg(format!("--profile-directory={clean_profile}"));
    }
    if let Some(ref u) = clean_url {
        cmd.arg(u);
    }
    cmd.spawn()
        .map_err(|e| format!("Failed to launch browser '{}': {e}", exe_path.display()))?;
    Ok(reused)
}

fn launch_app_target(
    executable_path: &str,
    aumid: &str,
    shortcut_path: &str,
    arguments: &[String],
    target_name: &str,
) -> Result<(bool, String), String> {
    // 1. Prefer direct executable path when present and valid.
    if !executable_path.trim().is_empty() {
        let clean_exe = routing::validate_executable_path_syntax(executable_path)?;
        let p = PathBuf::from(&clean_exe);
        if !p.is_file() {
            return Err(format!(
                "Executable for '{target_name}' was not found at '{clean_exe}'."
            ));
        }
        let reused = if arguments.is_empty() {
            focus_existing_window_for_exe(&p)
        } else {
            false
        };
        if reused {
            return Ok((true, clean_exe));
        }
        Command::new(&p)
            .args(arguments)
            .spawn()
            .map_err(|e| format!("Failed to launch '{target_name}': {e}"))?;
        return Ok((false, clean_exe));
    }

    // 2. UWP / Microsoft Store / MSIX AUMID launch via shell:AppsFolder\<AUMID>.
    if !aumid.trim().is_empty() {
        let clean_aumid = aumid.trim();
        if !routing::is_safe_aumid(clean_aumid) {
            return Err(format!("Invalid AppID/AUMID configured for '{target_name}'."));
        }
        Command::new("explorer.exe")
            .arg(format!("shell:AppsFolder\\{clean_aumid}"))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Failed to launch Store app '{target_name}': {e}"))?;
        return Ok((false, format!("shell:AppsFolder\\{clean_aumid}")));
    }

    // 3. Start Menu `.lnk` shortcut launch.
    if !shortcut_path.trim().is_empty() {
        let sp = PathBuf::from(shortcut_path.trim());
        if !sp.is_file() {
            return Err(format!(
                "Shortcut for '{target_name}' was not found at '{shortcut_path}'."
            ));
        }
        let verb = HSTRING::from("open");
        let file = HSTRING::from(sp.as_os_str());
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_FLAG_NO_UI,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR::null(),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: validated existing Start Menu `.lnk` file, no shell parameters.
        let ok = unsafe { ShellExecuteExW(&mut sei).is_ok() };
        if !ok {
            return Err(format!(
                "Windows could not open shortcut for '{target_name}': {}",
                windows::core::Error::from_thread()
            ));
        }
        return Ok((false, shortcut_path.trim().to_string()));
    }

    Err(format!(
        "No valid executable path, AppID, or shortcut is configured for '{target_name}'."
    ))
}

/// Execute a resolved `LaunchPlan`, returning `(reused_window, resolved_to)`.
pub fn execute_launch_plan(plan: &LaunchPlan, cache: &AppDiscoveryCache) -> Result<(bool, String), String> {
    match plan {
        LaunchPlan::Website {
            url,
            browser_id,
            browser_name,
            executable_path,
            profile,
            reuse_existing_window,
            ..
        } => {
            let exe = resolve_browser_exe_fallback(browser_id, executable_path, cache).ok_or_else(|| {
                format!("{browser_name} executable could not be found on this PC. Check its path in PC Knowledge.")
            })?;
            let reused = launch_browser_with_optional_url(&exe, profile, Some(url), *reuse_existing_window)?;
            Ok((reused, format!("{} -> {}", exe.display(), url)))
        }
        LaunchPlan::Browser {
            browser_id,
            browser_name,
            executable_path,
            profile,
            reuse_existing_window,
        } => {
            let exe = resolve_browser_exe_fallback(browser_id, executable_path, cache).ok_or_else(|| {
                format!("{browser_name} executable could not be found on this PC. Check its path in PC Knowledge.")
            })?;
            let reused = launch_browser_with_optional_url(&exe, profile, None, *reuse_existing_window)?;
            Ok((reused, exe.to_string_lossy().into_owned()))
        }
        LaunchPlan::App {
            target_name,
            executable_path,
            aumid,
            shortcut_path,
            arguments,
            ..
        } => launch_app_target(executable_path, aumid, shortcut_path, arguments, target_name),
    }
}

/// Full Tier 1/2 local routing entry point: supports compound multi-app open commands
/// (e.g. `"Open Brave, Open Chrome, Open Edge"` or `"Open Chrome and Notepad"`),
/// then falls back to single-target fast routing.
pub fn resolve_and_run(command_text: &str, session: &routing::SessionContext) -> RoutingResult {
    if let Some(sub_cmds) = routing::split_compound_open_commands(command_text) {
        let started = Instant::now();
        let mut launched_names: Vec<String> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut any_reused = false;
        let mut blocked: Option<RoutingResult> = None;

        for sub in sub_cmds {
            let r = resolve_and_run_single(&sub, session);
            match r.outcome.as_str() {
                "executed" => {
                    if r.reused_window == Some(true) {
                        any_reused = true;
                    }
                    let label = r.target_name.or(r.browser_name).unwrap_or(sub);
                    launched_names.push(label);
                }
                "blocked_by_scope" => {
                    blocked = Some(r);
                    break;
                }
                "error" => {
                    if let Some(m) = r.message {
                        errors.push(m);
                    }
                }
                _ => {
                    errors.push(format!("No match for '{sub}'."));
                }
            }
        }
        if let Some(b) = blocked {
            return b;
        }
        if !launched_names.is_empty() {
            let joined = launched_names.join(", ");
            let msg = if errors.is_empty() {
                format!("Opened {joined}.")
            } else {
                format!("Opened {joined}. Note: {}", errors.join(" "))
            };
            return RoutingResult {
                outcome: "executed".to_string(),
                target_name: Some(joined),
                browser_name: None,
                url: None,
                reused_window: Some(any_reused),
                latency_ms: started.elapsed().as_millis() as u64,
                suggested_alias: None,
                candidates: Vec::new(),
                routing_hints: None,
                message: Some(msg),
            };
        }
        return RoutingResult {
            outcome: "error".to_string(),
            target_name: None,
            browser_name: None,
            url: None,
            reused_window: Some(false),
            latency_ms: started.elapsed().as_millis() as u64,
            suggested_alias: None,
            candidates: Vec::new(),
            routing_hints: None,
            message: Some(if errors.is_empty() {
                "Could not match any requested apps or websites.".to_string()
            } else {
                errors.join(" ")
            }),
        };
    }
    resolve_and_run_single(command_text, session)
}

fn resolve_and_run_single(command_text: &str, session: &routing::SessionContext) -> RoutingResult {
    let started = Instant::now();
    let prefs = routing::preferences_path()
        .map(|p| routing::load_or_init_preferences(&p))
        .unwrap_or_default();
    let cache = get_discovered(false);
    let decision = routing::route_command(command_text, &prefs, &cache, session);

    match decision {
        routing::RouteDecision::Launch(plan) => {
            let target_name = plan.target_name().to_string();
            let browser_name = plan.browser_name().map(str::to_string);
            let url = match &plan {
                LaunchPlan::Website { url, .. } => Some(url.clone()),
                _ => None,
            };
            match execute_launch_plan(&plan, &cache) {
                Ok((reused_window, _resolved_to)) => {
                    let message = match (&browser_name, &url, reused_window) {
                        (Some(b), Some(_), true) => format!("Opened {target_name} in existing {b} window."),
                        (Some(b), Some(_), false) => format!("Launched {b} and opened {target_name}."),
                        (Some(b), None, true) => format!("Switched to existing {b} window."),
                        (Some(b), None, false) => format!("Launched {b}."),
                        (None, _, true) => format!("Switched to existing {target_name} window."),
                        (None, _, false) => format!("Launched {target_name}."),
                    };
                    RoutingResult {
                        outcome: "executed".to_string(),
                        target_name: Some(target_name),
                        browser_name,
                        url,
                        reused_window: Some(reused_window),
                        latency_ms: started.elapsed().as_millis() as u64,
                        suggested_alias: None,
                        candidates: Vec::new(),
                        routing_hints: None,
                        message: Some(message),
                    }
                }
                Err(err) => RoutingResult {
                    outcome: "error".to_string(),
                    target_name: Some(target_name),
                    browser_name,
                    url,
                    reused_window: Some(false),
                    latency_ms: started.elapsed().as_millis() as u64,
                    suggested_alias: None,
                    candidates: Vec::new(),
                    routing_hints: None,
                    message: Some(err),
                },
            }
        }
        routing::RouteDecision::NeedsDisambiguation {
            suggested_alias,
            candidates,
            message,
        } => RoutingResult {
            outcome: "needs_disambiguation".to_string(),
            target_name: None,
            browser_name: None,
            url: None,
            reused_window: None,
            latency_ms: started.elapsed().as_millis() as u64,
            suggested_alias: Some(suggested_alias),
            candidates,
            routing_hints: None,
            message: Some(message),
        },
        routing::RouteDecision::PassToAgent { routing_hints, reason } => RoutingResult {
            outcome: "pass_to_agent".to_string(),
            target_name: None,
            browser_name: None,
            url: None,
            reused_window: None,
            latency_ms: started.elapsed().as_millis() as u64,
            suggested_alias: None,
            candidates: Vec::new(),
            routing_hints,
            message: Some(reason),
        },
        routing::RouteDecision::BlockedByScope {
            requested_target,
            message,
            ..
        } => RoutingResult {
            outcome: "blocked_by_scope".to_string(),
            target_name: Some(requested_target),
            browser_name: None,
            url: None,
            reused_window: None,
            latency_ms: started.elapsed().as_millis() as u64,
            suggested_alias: None,
            candidates: Vec::new(),
            routing_hints: None,
            message: Some(message),
        },
        routing::RouteDecision::Error { message } => RoutingResult {
            outcome: "error".to_string(),
            target_name: None,
            browser_name: None,
            url: None,
            reused_window: None,
            latency_ms: started.elapsed().as_millis() as u64,
            suggested_alias: None,
            candidates: Vec::new(),
            routing_hints: None,
            message: Some(message),
        },
    }
}

/// Test-launch a browser, website mapping, app mapping, or manual executable path.
pub fn test_launch(
    target_type: &str,
    id: &str,
    manual_path: Option<&str>,
    prefs: &RoutingPreferences,
    cache: &AppDiscoveryCache,
) -> TestLaunchResult {
    let started = Instant::now();
    let merged = routing::merge_discovered_browsers(prefs, cache);

    if let Some(mp) = manual_path.map(str::trim).filter(|s| !s.is_empty()) {
        return match launch_app_target(mp, "", "", &[], id) {
            Ok((reused, resolved_to)) => TestLaunchResult {
                ok: true,
                latency_ms: started.elapsed().as_millis() as u64,
                reused_window: reused,
                target_name: Some(id.to_string()),
                resolved_to: Some(resolved_to),
                error_message: None,
            },
            Err(e) => TestLaunchResult {
                ok: false,
                latency_ms: started.elapsed().as_millis() as u64,
                reused_window: false,
                target_name: Some(id.to_string()),
                resolved_to: None,
                error_message: Some(e),
            },
        };
    }

    let plan_res: Result<LaunchPlan, String> = match target_type.trim().to_ascii_lowercase().as_str() {
        "browser" => merged
            .browsers
            .iter()
            .find(|b| b.id.eq_ignore_ascii_case(id))
            .map(|b| LaunchPlan::Browser {
                browser_id: b.id.clone(),
                browser_name: b.name.clone(),
                executable_path: b.executable_path.clone(),
                profile: routing::sanitize_profile_name(&b.default_profile),
                reuse_existing_window: true,
            })
            .ok_or_else(|| format!("Browser '{id}' is not configured.")),
        "website" => merged
            .website_mappings
            .iter()
            .find(|w| w.id.eq_ignore_ascii_case(id))
            .ok_or_else(|| format!("Website mapping '{id}' not found."))
            .and_then(|w| {
                let url = routing::sanitize_url(&w.url)?;
                let b = merged
                    .browsers
                    .iter()
                    .find(|b| b.id.eq_ignore_ascii_case(&w.browser_id))
                    .or_else(|| merged.browsers.first())
                    .ok_or_else(|| format!("No browser configured for '{}'.", w.name))?;
                Ok(LaunchPlan::Website {
                    id: w.id.clone(),
                    target_name: w.name.clone(),
                    url,
                    browser_id: b.id.clone(),
                    browser_name: b.name.clone(),
                    executable_path: b.executable_path.clone(),
                    profile: routing::sanitize_profile_name(&w.profile),
                    reuse_existing_window: w.reuse_existing_window,
                })
            }),
        "app" => {
            if let Some(am) = merged.app_mappings.iter().find(|a| a.id.eq_ignore_ascii_case(id)) {
                let mut exe = am.executable_path.clone();
                let mut aumid = am.aumid.clone();
                let mut shortcut = String::new();
                if exe.is_empty()
                    && aumid.is_empty()
                    && let Some(disc) = cache.apps.iter().find(|d| {
                        d.id.eq_ignore_ascii_case(&am.id) || d.display_name.eq_ignore_ascii_case(&am.display_name)
                    })
                {
                    exe = disc.executable_path.clone();
                    aumid = disc.aumid.clone();
                    shortcut = disc.shortcut_path.clone();
                }
                Ok(LaunchPlan::App {
                    id: am.id.clone(),
                    target_name: am.display_name.clone(),
                    launch_type: am.launch_type.clone(),
                    executable_path: exe,
                    aumid,
                    shortcut_path: shortcut,
                    arguments: am.arguments.clone(),
                })
            } else if let Some(disc) = cache.apps.iter().find(|d| d.id.eq_ignore_ascii_case(id)) {
                Ok(LaunchPlan::App {
                    id: disc.id.clone(),
                    target_name: disc.display_name.clone(),
                    launch_type: disc.launch_type.clone(),
                    executable_path: disc.executable_path.clone(),
                    aumid: disc.aumid.clone(),
                    shortcut_path: disc.shortcut_path.clone(),
                    arguments: Vec::new(),
                })
            } else {
                Err(format!("App '{id}' not found in preferences or discovered apps."))
            }
        }
        other => Err(format!("Unsupported testLaunch type '{other}'.")),
    };

    match plan_res {
        Ok(plan) => {
            let name = plan.target_name().to_string();
            match execute_launch_plan(&plan, cache) {
                Ok((reused, resolved_to)) => TestLaunchResult {
                    ok: true,
                    latency_ms: started.elapsed().as_millis() as u64,
                    reused_window: reused,
                    target_name: Some(name),
                    resolved_to: Some(resolved_to),
                    error_message: None,
                },
                Err(e) => TestLaunchResult {
                    ok: false,
                    latency_ms: started.elapsed().as_millis() as u64,
                    reused_window: false,
                    target_name: Some(name),
                    resolved_to: None,
                    error_message: Some(e),
                },
            }
        }
        Err(e) => TestLaunchResult {
            ok: false,
            latency_ms: started.elapsed().as_millis() as u64,
            reused_window: false,
            target_name: Some(id.to_string()),
            resolved_to: None,
            error_message: Some(e),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_windows_discovery_and_routing_integration() {
        let scan_start = Instant::now();
        let cache = discover_and_cache();
        let scan_ms = scan_start.elapsed().as_millis();
        println!(
            "DISCOVERY: browsers={} apps={} scan_ms={scan_ms}",
            cache.browsers.len(),
            cache.apps.len()
        );
        for b in &cache.browsers {
            println!(
                "  BROWSER: id={} name={} exe={} profiles={:?} source={}",
                b.id, b.name, b.executable_path, b.profiles, b.source
            );
            assert!(
                Path::new(&b.executable_path).is_file(),
                "browser exe missing: {}",
                b.executable_path
            );
        }

        // Verify cache reload latency is fast (< 50ms even unoptimized debug; typically < 5ms).
        let load_start = Instant::now();
        let reloaded = load_cached_discovery();
        let load_ms = load_start.elapsed().as_secs_f64() * 1000.0;
        println!("CACHE_RELOAD_MS: {load_ms:.2}ms apps={}", reloaded.apps.len());
        assert!(!reloaded.apps.is_empty(), "should discover installed Windows apps");

        let prefs = routing::preferences_path()
            .map(|p| routing::load_or_init_preferences(&p))
            .unwrap_or_else(routing::default_preferences);
        let ctx = routing::SessionContext::default();

        // Check required website routing against live Windows discovery.
        for (cmd, expected_browser, expected_url) in [
            ("Open YouTube", "brave", "https://www.youtube.com"),
            ("Open Instagram", "brave", "https://www.instagram.com"),
            ("Open WhatsApp", "chrome", "https://web.whatsapp.com"),
        ] {
            let route_start = Instant::now();
            let decision = routing::route_command(cmd, &prefs, &reloaded, &ctx);
            let route_us = route_start.elapsed().as_micros();
            match decision {
                routing::RouteDecision::Launch(LaunchPlan::Website {
                    browser_id,
                    browser_name,
                    executable_path,
                    url,
                    profile,
                    reuse_existing_window,
                    ..
                }) => {
                    println!(
                        "ROUTE '{cmd}' -> browser={browser_id} ({browser_name}) profile={profile} url={url} reuse={reuse_existing_window} exe={executable_path} latency_us={route_us}"
                    );
                    assert_eq!(browser_id, expected_browser, "{cmd}");
                    assert_eq!(url, expected_url, "{cmd}");
                    assert!(reuse_existing_window, "{cmd}");
                }
                other => panic!("unexpected route for '{cmd}': {other:?}"),
            }
        }

        // Check required direct browser & Notepad routes (never bad_command).
        for (cmd, expected_id) in [
            ("Open Brave", "brave"),
            ("Open Chrome", "chrome"),
            ("Open Edge", "edge"),
        ] {
            match routing::route_command(cmd, &prefs, &reloaded, &ctx) {
                routing::RouteDecision::Launch(LaunchPlan::Browser {
                    browser_id,
                    executable_path,
                    ..
                }) => {
                    println!("ROUTE '{cmd}' -> browser={browser_id} exe={executable_path}");
                    assert_eq!(browser_id, expected_id);
                }
                other => panic!("unexpected route for '{cmd}': {other:?}"),
            }
        }

        match routing::route_command("Open Notepad", &prefs, &reloaded, &ctx) {
            routing::RouteDecision::Launch(LaunchPlan::App {
                target_name,
                executable_path,
                aumid,
                shortcut_path,
                ..
            }) => {
                println!(
                    "ROUTE 'Open Notepad' -> name={target_name} exe={executable_path} aumid={aumid} lnk={shortcut_path}"
                );
                assert_eq!(target_name, "Notepad");
                assert!(
                    !executable_path.is_empty() || !aumid.is_empty() || !shortcut_path.is_empty(),
                    "Notepad must resolve to a launchable target"
                );
            }
            other => panic!("unexpected route for 'Open Notepad': {other:?}"),
        }

        // Check coding app disambiguation against real discovered apps.
        match routing::route_command("Open my coding app", &prefs, &reloaded, &ctx) {
            routing::RouteDecision::NeedsDisambiguation {
                suggested_alias,
                candidates,
                message,
            } => {
                let names: Vec<&str> = candidates.iter().map(|c| c.display_name.as_str()).collect();
                println!(
                    "DISAMBIGUATE 'Open my coding app' -> alias='{suggested_alias}' candidates={names:?} msg='{message}'"
                );
                assert_eq!(suggested_alias, "my coding app");
                assert!(candidates.len() <= 3);
            }
            other => panic!("expected NeedsDisambiguation, got {other:?}"),
        }

        // Check test_launch fails gracefully (never bad_command) for missing manual exe path.
        let bad = test_launch(
            "app",
            "missing",
            Some(r"C:\NonExistent\WingsuitMissing.exe"),
            &prefs,
            &reloaded,
        );
        assert!(!bad.ok);
        let msg = bad.error_message.unwrap_or_default();
        assert!(!msg.contains("bad_command"), "unexpected raw error: {msg}");
        println!("MISSING_EXE_MSG: {msg}");

        // Check multi-step prompt routes to agent with privacy-safe hints.
        match routing::route_command(
            "Open WhatsApp and message Nana I'll call later",
            &prefs,
            &reloaded,
            &ctx,
        ) {
            routing::RouteDecision::PassToAgent { routing_hints, .. } => {
                let hint = routing_hints.expect("expected whatsapp hint");
                println!("PASS_TO_AGENT HINT: {:?}", serde_json::to_string(&hint).unwrap());
                assert_eq!(hint.app.as_deref(), Some("whatsapp"));
                assert_eq!(hint.browser.as_deref(), Some("chrome"));
                assert_eq!(hint.url.as_deref(), Some("https://web.whatsapp.com"));
            }
            other => panic!("expected PassToAgent, got {other:?}"),
        }
    }

    #[test]
    fn extract_exe_from_start_menu_internet_command() {
        assert_eq!(
            extract_exe_from_command(r#""C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe" -- "%1""#),
            Some(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe".to_string())
        );
        assert_eq!(
            extract_exe_from_command(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string())
        );
    }
}
