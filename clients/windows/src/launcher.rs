//! Safe, OS-neutral validation and target resolution for `open "<target>"` on Windows.
//!
//! Only registered applications, Start Menu shortcuts, an explicit allowlist of
//! safe built-in System32 GUI utilities, well-known user folders, or validated
//! `http`/`https`/`mailto` links are accepted. Shell interpreters, scripts,
//! administrative LOLBins, UNC paths, traversal, and arbitrary command syntax
//! are refused before any OS call happens.

use std::path::{Path, PathBuf};

pub const MAX_TARGET_CHARS: usize = 200;

/// Executables (stem lowercased, without `.exe`) never launched via `open`.
pub const DENIED_BINARIES: &[&str] = &[
    "cmd",
    "powershell",
    "pwsh",
    "wscript",
    "cscript",
    "mshta",
    "rundll32",
    "regsvr32",
    "msiexec",
    "reg",
    "regedit",
    "schtasks",
    "sc",
    "vssadmin",
    "bcdedit",
    "diskpart",
    "format",
    "wmic",
    "certutil",
    "bitsadmin",
    "taskkill",
    "shutdown",
    "conhost",
    "wt",
    "bash",
    "sh",
    "wsl",
    "python",
    "pythonw",
    "node",
    "perl",
    "ruby",
    "net",
    "net1",
    "takeown",
    "icacls",
    "cipher",
];

/// File extensions that must never be launched directly by `open`.
pub const DENIED_EXTENSIONS: &[&str] = &[
    "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "msi", "msp", "reg", "scr",
    "pif", "com", "cpl", "msc", "inf", "dll", "sys",
];

/// Safe built-in Windows GUI utilities resolvable directly from System32.
pub const SAFE_SYSTEM_APPS: &[(&str, &str, &str)] = &[
    ("notepad", "notepad.exe", "Notepad"),
    ("calc", "calc.exe", "Calculator"),
    ("calculator", "calc.exe", "Calculator"),
    ("mspaint", "mspaint.exe", "Paint"),
    ("paint", "mspaint.exe", "Paint"),
    ("explorer", "explorer.exe", "File Explorer"),
    ("file explorer", "explorer.exe", "File Explorer"),
    ("snippingtool", "SnippingTool.exe", "Snipping Tool"),
    ("snipping tool", "SnippingTool.exe", "Snipping Tool"),
    ("charmap", "charmap.exe", "Character Map"),
    ("osk", "osk.exe", "On-Screen Keyboard"),
    ("wordpad", "write.exe", "WordPad"),
];

/// Known user folder aliases (relative to user home directory).
pub const KNOWN_FOLDERS: &[(&str, &str)] = &[
    ("home", ""),
    ("home folder", ""),
    ("desktop", "Desktop"),
    ("documents", "Documents"),
    ("downloads", "Downloads"),
    ("pictures", "Pictures"),
    ("music", "Music"),
    ("videos", "Videos"),
    ("movies", "Videos"),
];

/// One catalog entry discovered on the host (App Paths registry, Start Menu `.lnk`, or System32).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    pub name: String,
    pub aliases: Vec<String>,
    pub kind: AppEntryKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEntryKind {
    Executable(PathBuf),
    Shortcut(PathBuf),
}

/// Validated, safe target ready for execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedOpen {
    Executable { path: PathBuf, display_name: String },
    Shortcut { path: PathBuf, display_name: String },
    Folder { path: PathBuf },
    Url { url: String, is_mailto: bool },
}

impl ResolvedOpen {
    pub fn protocol_kind(&self) -> &'static str {
        match self {
            ResolvedOpen::Executable { .. } | ResolvedOpen::Shortcut { .. } => "app",
            ResolvedOpen::Folder { .. } => "folder",
            ResolvedOpen::Url { is_mailto: true, .. } => "draft",
            ResolvedOpen::Url { is_mailto: false, .. } => "url",
        }
    }

    pub fn display_name(&self) -> Option<String> {
        match self {
            ResolvedOpen::Executable { display_name, .. } | ResolvedOpen::Shortcut { display_name, .. } => {
                Some(display_name.clone())
            }
            ResolvedOpen::Folder { path } => path.file_name().map(|s| s.to_string_lossy().into_owned()),
            ResolvedOpen::Url { .. } => None,
        }
    }
}

/// Validate target string before looking anything up or prompting confirmation.
pub fn validate_target_syntax(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_TARGET_CHARS {
        return Err("bad_command: open needs a non-empty target (1-200 chars)".into());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("bad_command: invalid control character in open target".into());
    }
    // Check explicit URI scheme first so refused schemes never fall through to app lookup.
    if let Some((scheme, _)) = split_scheme(trimmed) {
        validate_url_target(trimmed, &scheme)?;
        return Ok(trimmed.to_string());
    }
    // Disallow shell metacharacters, wildcards, and redirection operators.
    if trimmed
        .chars()
        .any(|c| matches!(c, '&' | '|' | ';' | '<' | '>' | '`' | '$' | '*' | '?' | '"' | '\''))
    {
        return Err(format!("bad_command: unsafe characters in open target '{trimmed}'"));
    }
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return Err("bad_command: UNC network paths are denied".into());
    }
    if trimmed.split(['\\', '/']).any(|seg| seg == "..") {
        return Err("bad_command: relative path traversal is denied".into());
    }
    if is_denied_binary_or_ext(trimmed) {
        return Err(format!(
            "bad_command: launching shell or system utility '{trimmed}' is denied"
        ));
    }
    Ok(trimmed.to_string())
}

pub fn is_denied_binary_or_ext(candidate: &str) -> bool {
    let file = candidate.rsplit(['\\', '/']).next().unwrap_or(candidate).trim();
    if file.is_empty() {
        return true;
    }
    let low = file.to_ascii_lowercase();
    if let Some((_, ext)) = low.rsplit_once('.')
        && DENIED_EXTENSIONS.contains(&ext)
    {
        return true;
    }
    let stem = low.strip_suffix(".exe").unwrap_or(&low);
    DENIED_BINARIES.contains(&stem)
}

pub fn is_url_target(raw: &str) -> bool {
    split_scheme(raw.trim()).is_some()
}

fn split_scheme(s: &str) -> Option<(String, &str)> {
    let colon = s.find(':')?;
    let head = &s[..colon];
    if head.len() >= 2
        && head.as_bytes()[0].is_ascii_alphabetic()
        && head
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        Some((head.to_ascii_lowercase(), &s[colon + 1..]))
    } else {
        None
    }
}

fn validate_url_target(raw: &str, scheme: &str) -> Result<(), String> {
    if !matches!(scheme, "http" | "https" | "mailto") {
        return Err("open_scheme_refused".into());
    }
    if raw.contains('\\') || raw.chars().any(char::is_whitespace) || raw.contains(['"', '<', '>']) {
        return Err("open_invalid_url".into());
    }
    let rest = raw.split_once(':').map(|(_, r)| r).unwrap_or("");
    if scheme == "mailto" {
        if rest.starts_with("//") || rest.contains('#') {
            return Err("open_invalid_url".into());
        }
        let (addr, query) = rest.split_once('?').unwrap_or((rest, ""));
        if addr.is_empty() || !addr.contains('@') || addr.contains(['/', ':', ',', ';', '&', '%']) {
            return Err("open_invalid_url".into());
        }
        if !query.is_empty()
            && query.split('&').any(|pair| {
                let Some((k, _)) = pair.split_once('=') else {
                    return true;
                };
                !matches!(k.to_ascii_lowercase().as_str(), "subject" | "body")
            })
        {
            return Err("open_invalid_url".into());
        }
        return Ok(());
    }
    let Some(after) = rest.strip_prefix("//") else {
        return Err("open_invalid_url".into());
    };
    let authority = after.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains('%') || authority.ends_with(':') {
        return Err("open_invalid_url".into());
    }
    Ok(())
}

/// Extract ANSI/Unicode LocalBasePath from a Windows `.lnk` (MS-SHLLINK) binary when present,
/// so unsafe shortcut targets (e.g. `cmd.exe`, `powershell.exe`) are filtered cleanly.
pub fn lnk_local_base_path(data: &[u8]) -> Option<String> {
    if data.len() < 76 || data[0..4] != [0x4C, 0x00, 0x00, 0x00] {
        return None;
    }
    let flags = u32::from_le_bytes(data[20..24].try_into().ok()?);
    let mut off = 76usize;
    if (flags & 0x01) != 0 {
        // HasLinkTargetIDList: 2-byte IDListSize precedes IDList bytes.
        let id_len = u16::from_le_bytes(data.get(off..off + 2)?.try_into().ok()?) as usize;
        off = off.checked_add(2 + id_len)?;
    }
    if (flags & 0x02) == 0 {
        return None;
    }
    // HasLinkInfo
    let info_size = u32::from_le_bytes(data.get(off..off + 4)?.try_into().ok()?) as usize;
    let info_end = off.checked_add(info_size)?;
    let hdr_size = u32::from_le_bytes(data.get(off + 4..off + 8)?.try_into().ok()?) as usize;
    let info_flags = u32::from_le_bytes(data.get(off + 8..off + 12)?.try_into().ok()?) as usize;
    if (info_flags & 0x01) == 0 {
        return None;
    }
    // Prefer Unicode LocalBasePathOffsetUnicode at header offset 0x1C when LinkInfoHeaderSize >= 0x24.
    if hdr_size >= 0x24
        && let Some(u_slice) = data.get(off + 28..off + 32)
    {
        let u_off = u32::from_le_bytes(u_slice.try_into().ok()?) as usize;
        if let Some(bytes) = data.get(off + u_off..info_end) {
            let u16s: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&v| v != 0)
                .collect();
            if !u16s.is_empty() {
                return Some(String::from_utf16_lossy(&u16s));
            }
        }
    }
    let a_off = u32::from_le_bytes(data.get(off + 16..off + 20)?.try_into().ok()?) as usize;
    let bytes = data.get(off + a_off..info_end)?;
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

/// Normalize query tokens for resilient Start Menu / App Paths matching (`"brave"` -> `"Brave Browser"`).
fn norm_app_key(s: &str) -> String {
    let trimmed = s.trim().to_ascii_lowercase();
    let no_ext = trimmed
        .strip_suffix(".exe")
        .or_else(|| trimmed.strip_suffix(".lnk"))
        .unwrap_or(&trimmed);
    no_ext
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == ' ')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Pure target resolution over a discovered host catalog and optional directory check.
pub fn resolve_with_catalog(
    raw: &str,
    catalog: &[AppEntry],
    home_dir: Option<&Path>,
    is_dir: impl Fn(&Path) -> bool,
) -> Result<ResolvedOpen, String> {
    let clean = validate_target_syntax(raw)?;
    if let Some((scheme, _)) = split_scheme(&clean) {
        return Ok(ResolvedOpen::Url {
            url: clean,
            is_mailto: scheme == "mailto",
        });
    }

    // 1. Explicit existing local folder path (drive root or backslash path, non-UNC).
    let looks_like_path = clean.contains(['\\', '/']);
    if looks_like_path {
        let p = PathBuf::from(&clean);
        if is_dir(&p) {
            return Ok(ResolvedOpen::Folder { path: p });
        }
        return Err("open_not_found".into());
    }

    let q_norm = norm_app_key(&clean);
    if q_norm.is_empty() {
        return Err("open_not_found".into());
    }

    // 2. Known user folders ("Downloads", "Desktop", ...).
    if let Some(home) = home_dir
        && let Some((_, sub)) = KNOWN_FOLDERS.iter().find(|(alias, _)| *alias == q_norm)
    {
        let folder = if sub.is_empty() {
            home.to_path_buf()
        } else {
            home.join(sub)
        };
        if is_dir(&folder) {
            return Ok(ResolvedOpen::Folder { path: folder });
        }
    }

    // Verify no catalog match resolves to a denied binary (defense in depth).
    let valid_entry = |entry: &AppEntry| -> Option<ResolvedOpen> {
        match &entry.kind {
            AppEntryKind::Executable(path) => {
                if is_denied_binary_or_ext(&path.to_string_lossy()) {
                    return None;
                }
                Some(ResolvedOpen::Executable {
                    path: path.clone(),
                    display_name: entry.name.clone(),
                })
            }
            AppEntryKind::Shortcut(path) => Some(ResolvedOpen::Shortcut {
                path: path.clone(),
                display_name: entry.name.clone(),
            }),
        }
    };

    // Pass 1: exact normalized alias or name match.
    for entry in catalog {
        let exact = norm_app_key(&entry.name) == q_norm || entry.aliases.iter().any(|a| norm_app_key(a) == q_norm);
        if exact && let Some(res) = valid_entry(entry) {
            return Ok(res);
        }
    }

    // Pass 2: word-prefix match (e.g., "brave" matches "Brave Browser", "code" matches "Visual Studio Code"? prefix first).
    if q_norm.len() >= 2 {
        for entry in catalog {
            let matches_prefix = norm_app_key(&entry.name).starts_with(&q_norm)
                || entry.aliases.iter().any(|a| norm_app_key(a).starts_with(&q_norm));
            if matches_prefix && let Some(res) = valid_entry(entry) {
                return Ok(res);
            }
        }
    }

    Err("open_not_found".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_catalog() -> Vec<AppEntry> {
        vec![
            AppEntry {
                name: "Brave Browser".into(),
                aliases: vec!["brave".into(), "brave.exe".into()],
                kind: AppEntryKind::Executable(PathBuf::from(
                    r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
                )),
            },
            AppEntry {
                name: "Notepad".into(),
                aliases: vec!["notepad".into(), "notepad.exe".into()],
                kind: AppEntryKind::Executable(PathBuf::from(r"C:\Windows\System32\notepad.exe")),
            },
            AppEntry {
                name: "Calculator".into(),
                aliases: vec!["calc".into(), "calculator".into()],
                kind: AppEntryKind::Shortcut(PathBuf::from(
                    r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Calculator.lnk",
                )),
            },
        ]
    }

    #[test]
    fn resolves_registered_app_shortcut_folder_and_urls() {
        let cat = sample_catalog();
        let home = PathBuf::from(r"C:\Home\demo");
        let dl_path = home.join("Downloads");
        let is_dir = |p: &Path| p == dl_path || p == Path::new(r"C:\Projects");

        let brave = resolve_with_catalog("brave", &cat, Some(&home), is_dir).unwrap();
        assert_eq!(brave.protocol_kind(), "app");
        assert_eq!(brave.display_name().as_deref(), Some("Brave Browser"));

        let calc = resolve_with_catalog("calculator", &cat, Some(&home), is_dir).unwrap();
        assert_eq!(calc.protocol_kind(), "app");
        assert!(matches!(calc, ResolvedOpen::Shortcut { .. }));

        let dl = resolve_with_catalog("Downloads", &cat, Some(&home), is_dir).unwrap();
        assert_eq!(dl.protocol_kind(), "folder");

        let explicit_dir = resolve_with_catalog(r"C:\Projects", &cat, Some(&home), is_dir).unwrap();
        assert_eq!(explicit_dir.protocol_kind(), "folder");

        let url = resolve_with_catalog("https://example.com/docs", &cat, Some(&home), is_dir).unwrap();
        assert_eq!(url.protocol_kind(), "url");

        let mail = resolve_with_catalog("mailto:dev@example.com?subject=Hi", &cat, Some(&home), is_dir).unwrap();
        assert_eq!(mail.protocol_kind(), "draft");
    }

    #[test]
    fn rejects_unknown_apps_dangerous_shells_schemes_and_injections() {
        let cat = sample_catalog();
        let home = PathBuf::from(r"C:\Home\demo");
        let no_dir = |_: &Path| false;

        assert_eq!(
            resolve_with_catalog("NonexistentApp99", &cat, Some(&home), no_dir).unwrap_err(),
            "open_not_found"
        );
        for blocked in [
            "cmd",
            "cmd.exe",
            "powershell",
            "pwsh",
            "mshta",
            "rundll32",
            "regsvr32",
            "brave & calc",
            "notepad | whoami",
            r"\\fileserver\share\app.exe",
            r"..\..\Windows\System32\cmd.exe",
            "evil.bat",
            "script.ps1",
        ] {
            let err = resolve_with_catalog(blocked, &cat, Some(&home), no_dir).unwrap_err();
            assert!(err.starts_with("bad_command:"), "{blocked}: {err}");
        }
        assert_eq!(
            resolve_with_catalog("file:///C:/Windows/System32/cmd.exe", &cat, Some(&home), no_dir).unwrap_err(),
            "open_scheme_refused"
        );
        assert_eq!(
            resolve_with_catalog("javascript:alert(1)", &cat, Some(&home), no_dir).unwrap_err(),
            "open_scheme_refused"
        );
        assert_eq!(
            resolve_with_catalog("https://user:pass@example.com", &cat, Some(&home), no_dir).unwrap_err(),
            "open_invalid_url"
        );
    }

    #[test]
    fn refuses_denied_executable_even_if_present_in_catalog() {
        let poisoned = vec![AppEntry {
            name: "Tricky".into(),
            aliases: vec!["tricky".into()],
            kind: AppEntryKind::Executable(PathBuf::from(r"C:\Windows\System32\powershell.exe")),
        }];
        let err = resolve_with_catalog("tricky", &poisoned, None, |_| false).unwrap_err();
        assert_eq!(err, "open_not_found");
    }

    #[test]
    fn lnk_parser_extracts_local_base_path_and_flags_denied_targets() {
        // Minimal MS-SHLLINK with HasLinkInfo (0x02), header size 0x1C, LocalBasePath at 0x1C.
        let path_bytes = b"C:\\Windows\\System32\\cmd.exe\0";
        let info_size = (0x1Cu32 + path_bytes.len() as u32).to_le_bytes();
        let mut buf = vec![0u8; 76];
        buf[0..4].copy_from_slice(&[0x4C, 0, 0, 0]);
        buf[20..24].copy_from_slice(&2u32.to_le_bytes()); // HasLinkInfo
        buf.extend_from_slice(&info_size);
        buf.extend_from_slice(&0x1Cu32.to_le_bytes()); // LinkInfoHeaderSize
        buf.extend_from_slice(&1u32.to_le_bytes()); // VolumeIDAndLocalBasePath
        buf.extend_from_slice(&0u32.to_le_bytes()); // VolumeIDOffset
        buf.extend_from_slice(&0x1Cu32.to_le_bytes()); // LocalBasePathOffset
        buf.extend_from_slice(&0u32.to_le_bytes()); // CommonNetworkRelativeLinkOffset
        buf.extend_from_slice(&0u32.to_le_bytes()); // CommonPathSuffixOffset
        buf.extend_from_slice(path_bytes);
        let parsed = lnk_local_base_path(&buf).unwrap();
        assert_eq!(parsed, r"C:\Windows\System32\cmd.exe");
        assert!(is_denied_binary_or_ext(&parsed));
    }
}
