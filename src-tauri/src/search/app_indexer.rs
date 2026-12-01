use crate::storage::{AppRow, Db, DbError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use thiserror::Error;

/// Application icons extracted since the process started.
///
/// Diagnostic counter for the memory audit. Icon extraction goes through the
/// platform's native image APIs, so pairing this with the process footprint
/// shows what an app scan costs per icon and whether rescans compound it.
static ICONS_EXTRACTED: AtomicUsize = AtomicUsize::new(0);

/// Read the process-lifetime count of extracted application icons.
pub fn icons_extracted() -> usize {
    ICONS_EXTRACTED.load(Ordering::Relaxed)
}

/// Whether `cached` exists and is no older than `source`.
///
/// Icon extraction is by far the most expensive step of an application scan, so
/// the cached PNG is reused until the bundle it was taken from changes.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn is_cache_fresh(cached: &std::path::Path, source: &std::path::Path) -> bool {
    let Ok(cached_at) = std::fs::metadata(cached).and_then(|m| m.modified()) else {
        return false;
    };
    match std::fs::metadata(source).and_then(|m| m.modified()) {
        Ok(source_at) => cached_at >= source_at,
        // The source's age is unknown, so keep the cached icon rather than
        // paying for a re-extraction on every scan.
        Err(_) => true,
    }
}

/// Errors raised while discovering or indexing installed applications.
#[derive(Debug, Error)]
pub enum AppIndexError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("db error: {0}")]
    Db(#[from] DbError),
    /// Only constructed by the Linux and macOS discovery code.
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    #[error("parse error: {0}")]
    Parse(String),
}

/// A folder the application scan looks in, and whether it exists on this machine.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AppScanLocation {
    pub path:   String,
    pub exists: bool,
}

/// What an application scan found and whether it changed the stored index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppScanOutcome {
    pub count:   usize,
    pub changed: bool,
}

/// Deepest folder level the macOS walk descends to below a scan folder.
///
/// Level 1 covers folders such as Utilities and vendor folders like
/// "DaVinci Resolve"; the extra levels leave room for vendors that nest one
/// more folder without walking arbitrarily deep trees.
#[cfg(any(test, target_os = "macos"))]
const MAX_APP_DEPTH: usize = 3;

/// The folders the application scan uses on this OS, each marked with whether
/// it exists. The scan, onboarding and Settings all read this one list.
pub fn app_scan_locations() -> Vec<AppScanLocation> {
    candidate_dirs()
        .into_iter()
        .map(|path| AppScanLocation {
            exists: path.is_dir(),
            path:   path.to_string_lossy().into_owned(),
        })
        .collect()
}

/// Every folder the scan would use on this OS, present or not.
fn candidate_dirs() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    return macos_dirs(dirs::home_dir().as_deref());
    #[cfg(target_os = "linux")]
    return linux_dirs(Path::new("/"), dirs::data_local_dir().as_deref());
    #[cfg(target_os = "windows")]
    return windows_dirs(
        dirs::data_dir().as_deref(),
        &std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\ProgramData")),
    );
    #[allow(unreachable_code)]
    Vec::new()
}

/// macOS scan folders: the system and per-user Applications folders plus the
/// sealed system volume's own Applications folder (Calculator, Notes, Terminal).
#[cfg(any(test, target_os = "macos"))]
fn macos_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("/Applications")];
    if let Some(home) = home {
        dirs.push(home.join("Applications"));
    }
    dirs.push(PathBuf::from("/System/Applications"));
    dirs
}

/// Linux scan folders for `.desktop` entries, including the Flatpak (system
/// and per-user) and Snap export folders. `system_root` is `/` outside tests.
#[cfg(any(test, target_os = "linux"))]
fn linux_dirs(system_root: &Path, data_home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = vec![system_root.join("usr/share/applications")];
    if let Some(home) = data_home {
        dirs.push(home.join("applications"));
    }
    dirs.push(system_root.join("var/lib/flatpak/exports/share/applications"));
    if let Some(home) = data_home {
        dirs.push(home.join("flatpak/exports/share/applications"));
    }
    dirs.push(system_root.join("var/lib/snapd/desktop/applications"));
    dirs
}

/// Windows scan folders: the per-user and all-users Start Menu Programs folders.
/// Microsoft Store apps do not place shortcuts here, so they are not covered.
#[cfg(any(test, target_os = "windows"))]
fn windows_dirs(app_data: Option<&Path>, program_data: &Path) -> Vec<PathBuf> {
    let programs = Path::new("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs");
    let mut dirs = Vec::new();
    if let Some(app_data) = app_data {
        dirs.push(app_data.join(&programs));
    }
    dirs.push(program_data.join(&programs));
    dirs
}

/// Keep only the candidate folders that exist, so missing ones are skipped.
fn existing_dirs(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    candidates.into_iter().filter(|d| d.is_dir()).collect()
}

/// Find `.app` bundles under `root`, descending into ordinary folders up to
/// `max_depth` levels but never into a bundle itself. Unreadable folders are
/// skipped rather than failing the scan.
#[cfg(any(test, target_os = "macos"))]
fn find_app_bundles(root: &Path, max_depth: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    walk_for_bundles(root, 0, max_depth, &mut found);
    found.sort();
    found
}

#[cfg(any(test, target_os = "macos"))]
fn walk_for_bundles(dir: &Path, depth: usize, max_depth: usize, out: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            tracing::debug!("app_indexer: skipping unreadable {}: {}", dir.display(), e);
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("app") {
            // Follows a symlinked bundle, but the bundle is never walked into.
            if path.is_dir() {
                out.push(path);
            }
            continue;
        }
        // `file_type` does not follow symlinks, so linked folders are not
        // walked and a link cycle cannot loop the scan.
        let is_plain_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_plain_dir && depth < max_depth {
            walk_for_bundles(&path, depth + 1, max_depth, out);
        }
    }
}

/// Scan installed applications and bring the applications table in line with
/// what is on disk. The table is only written when something changed, so a
/// normal launch costs no database writes. Returns the count and whether the
/// stored index changed.
pub async fn run_app_scan(db: &Db) -> Result<AppScanOutcome, AppIndexError> {
    let dirs = existing_dirs(candidate_dirs());
    let apps = discover_apps(&dirs);
    let count = apps.len();
    let changed = db.sync_apps(&apps).await?;
    tracing::info!(count, changed, "app_indexer: application scan finished");
    Ok(AppScanOutcome { count, changed })
}

/// Discover installed applications in `dirs` for the current platform.
#[allow(unused_variables)]
fn discover_apps(dirs: &[PathBuf]) -> Vec<AppRow> {
    #[cfg(target_os = "linux")]
    return linux::discover(dirs);
    #[cfg(target_os = "windows")]
    return windows::discover(dirs);
    #[cfg(target_os = "macos")]
    return macos::discover(dirs);
    #[allow(unreachable_code)]
    Vec::new()
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::fs;

    /// Read the `.desktop` entries in each scan folder. Unreadable folders and
    /// entries are skipped rather than failing the scan.
    pub fn discover(dirs: &[PathBuf]) -> Vec<AppRow> {
        let mut apps = Vec::new();
        for dir in dirs {
            let entries = match fs::read_dir(dir) {
                Ok(entries) => entries,
                Err(e) => {
                    tracing::debug!("app_indexer: skipping unreadable {}: {}", dir.display(), e);
                    continue;
                }
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                    continue;
                }
                if let Ok(app) = parse_desktop_file(&path) {
                    apps.push(app);
                }
            }
        }
        apps
    }

    fn parse_desktop_file(path: &std::path::Path) -> Result<AppRow, AppIndexError> {
        let content = fs::read_to_string(path)?;
        let mut app = parse_desktop_content(&content, &path.to_string_lossy())?;
        // Resolve the raw `Icon=` value (a theme name or path) to a renderable
        // file path, or None when no icon file can be found.
        app.icon_path = app.icon_path.as_deref().and_then(resolve_icon);
        Ok(app)
    }

    /// Resolve a .desktop `Icon=` value to an absolute PNG/SVG path, or None.
    /// Absolute paths are returned as-is when they exist; theme names are looked
    /// up in the standard XDG hicolor and pixmaps directories.
    fn resolve_icon(name_or_path: &str) -> Option<String> {
        if name_or_path.starts_with('/') {
            return std::path::Path::new(name_or_path)
                .exists()
                .then(|| name_or_path.to_string());
        }
        let name = name_or_path;
        let local = dirs::data_local_dir().unwrap_or_default();
        let search_dirs = [
            local.join(format!("icons/hicolor/48x48/apps/{}.png", name)),
            local.join(format!("icons/hicolor/scalable/apps/{}.svg", name)),
            std::path::PathBuf::from(format!("/usr/share/icons/hicolor/48x48/apps/{}.png", name)),
            std::path::PathBuf::from(format!("/usr/share/icons/hicolor/scalable/apps/{}.svg", name)),
            std::path::PathBuf::from(format!("/usr/share/icons/hicolor/128x128/apps/{}.png", name)),
            std::path::PathBuf::from(format!("/usr/share/pixmaps/{}.png", name)),
            std::path::PathBuf::from(format!("/usr/share/pixmaps/{}.svg", name)),
        ];
        search_dirs
            .into_iter()
            .find(|p| p.exists())
            .map(|p| p.to_string_lossy().to_string())
    }

    /// Parse the `[Desktop Entry]` section of a .desktop file body into an [`AppRow`].
    /// Returns an error for hidden entries, non-application types, or missing fields.
    fn parse_desktop_content(content: &str, source_path: &str) -> Result<AppRow, AppIndexError> {
        let mut name = None;
        let mut exec = None;
        let mut icon = None;
        let mut in_desktop_entry = false;
        for line in content.lines() {
            let line = line.trim();
            if line == "[Desktop Entry]" {
                in_desktop_entry = true;
                continue;
            }
            if line.starts_with('[') {
                in_desktop_entry = false;
            }
            if !in_desktop_entry {
                continue;
            }
            // `strip_prefix("Name=")` only matches the canonical key, so localised
            // variants such as `Name[fr]=` are skipped automatically.
            if let Some(value) = line.strip_prefix("Name=") {
                name = Some(value.to_string());
            } else if let Some(raw) = line.strip_prefix("Exec=") {
                // Strip field codes like %f %u %F %U from the exec string.
                exec = Some(
                    raw.split_whitespace()
                        .filter(|s| !s.starts_with('%'))
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            } else if let Some(value) = line.strip_prefix("Icon=") {
                icon = Some(value.to_string());
            } else if line.starts_with("NoDisplay=true") || line.starts_with("Hidden=true") {
                return Err(AppIndexError::Parse("hidden app".into()));
            } else if line.starts_with("Type=") && !line.contains("Application") {
                return Err(AppIndexError::Parse("not an application".into()));
            }
        }
        match (name, exec) {
            (Some(n), Some(e)) => Ok(AppRow {
                id: 0,
                name: n,
                exec: e,
                icon_path: icon,
                platform: "linux".into(),
                source_path: source_path.to_string(),
            }),
            _ => Err(AppIndexError::Parse("missing Name or Exec".into())),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const FIREFOX: &str = "\
[Desktop Entry]
Name=Firefox
Name[fr]=Renard de feu
Exec=firefox %u
Icon=firefox
Type=Application";

        #[test]
        fn parse_desktop_returns_name_and_exec() {
            let app = parse_desktop_content(FIREFOX, "/usr/share/applications/firefox.desktop")
                .expect("should parse");
            assert_eq!(app.name, "Firefox");
            assert_eq!(app.exec, "firefox");
            assert_eq!(app.icon_path.as_deref(), Some("firefox"));
            assert_eq!(app.platform, "linux");
        }

        #[test]
        fn parse_desktop_nodisplay_returns_err() {
            let hidden = "[Desktop Entry]\nName=Secret\nExec=secret\nNoDisplay=true";
            assert!(parse_desktop_content(hidden, "/x.desktop").is_err());
        }

        #[test]
        fn parse_desktop_strips_field_codes() {
            let entry = "[Desktop Entry]\nName=Editor\nExec=editor --flag %F %u %i\nType=Application";
            let app = parse_desktop_content(entry, "/x.desktop").unwrap();
            assert_eq!(app.exec, "editor --flag");
        }

        #[test]
        fn parse_desktop_missing_exec_returns_err() {
            let entry = "[Desktop Entry]\nName=NoExec\nType=Application";
            assert!(parse_desktop_content(entry, "/x.desktop").is_err());
        }

        #[test]
        fn resolve_icon_returns_existing_absolute_path() {
            let file = std::env::temp_dir().join(format!("synapt_icon_{}.png", uuid::Uuid::new_v4()));
            std::fs::write(&file, b"x").unwrap();
            let path = file.to_string_lossy().to_string();
            assert_eq!(resolve_icon(&path), Some(path.clone()));
            std::fs::remove_file(&file).ok();
        }

        #[test]
        fn resolve_icon_missing_absolute_path_returns_none() {
            let path = format!("/nonexistent/{}/icon.png", uuid::Uuid::new_v4());
            assert_eq!(resolve_icon(&path), None);
        }

        #[test]
        fn resolve_icon_unknown_theme_name_returns_none() {
            // A name that cannot exist in any icon directory resolves to None.
            let name = format!("synapt-no-such-icon-{}", uuid::Uuid::new_v4());
            assert_eq!(resolve_icon(&name), None);
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;

    /// Collect `.lnk` shortcuts from each Start Menu Programs folder, recursing
    /// into subfolders. Unreadable folders are skipped rather than failing.
    pub fn discover(dirs: &[PathBuf]) -> Vec<AppRow> {
        let mut apps = Vec::new();
        for dir in dirs {
            scan_lnk_dir(dir, &mut apps);
        }
        apps
    }

    fn scan_lnk_dir(dir: &Path, apps: &mut Vec<AppRow>) {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => {
                tracing::debug!("app_indexer: skipping unreadable {}: {}", dir.display(), e);
                return;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan_lnk_dir(&path, apps);
            } else if path.extension().and_then(|e| e.to_str()) == Some("lnk") {
                let name = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                if name.is_empty() {
                    continue;
                }
                apps.push(AppRow {
                    id: 0,
                    name,
                    // The .lnk path is launched via the shell, which resolves the target.
                    exec: path.to_string_lossy().to_string(),
                    // Extract the shortcut's icon to a PNG cache file; None if it fails.
                    icon_path: extract_icon(&path),
                    platform: "windows".into(),
                    source_path: path.to_string_lossy().to_string(),
                });
            }
        }
    }

    /// Extract a shortcut's icon, encode it as a PNG, cache it under the user's
    /// cache directory, and return that path. None if extraction fails.
    fn extract_icon(path: &std::path::Path) -> Option<String> {
        use sha2::{Digest, Sha256};
        let cache_dir = dirs::cache_dir()?.join("synapt").join("app-icons");
        std::fs::create_dir_all(&cache_dir).ok()?;
        let digest = Sha256::digest(path.to_string_lossy().as_bytes());
        let out = cache_dir.join(format!("{:x}.png", digest));
        if super::is_cache_fresh(&out, path) {
            return Some(out.to_string_lossy().to_string());
        }

        super::ICONS_EXTRACTED.fetch_add(1, super::Ordering::Relaxed);
        let png = icon_png_bytes(path)?;
        std::fs::write(&out, &png).ok()?;
        Some(out.to_string_lossy().to_string())
    }

    /// Load the file's associated large icon via the shell and encode it as PNG
    /// RGBA bytes. The shell resolves a `.lnk` to its target's icon.
    fn icon_png_bytes(path: &std::path::Path) -> Option<Vec<u8>> {
        use std::os::windows::ffi::OsStrExt;
        use ::windows::core::PCWSTR;
        use ::windows::Win32::UI::Shell::{
            SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
        };
        use ::windows::Win32::UI::WindowsAndMessaging::DestroyIcon;

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        unsafe {
            let mut shfi = SHFILEINFOW::default();
            let ok = SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                Default::default(),
                Some(&mut shfi as *mut _),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            );
            if ok == 0 || shfi.hIcon.0.is_null() {
                return None;
            }
            let result = hicon_to_png(shfi.hIcon);
            let _ = DestroyIcon(shfi.hIcon);
            result
        }
    }

    /// Convert an HICON to PNG (RGBA) bytes via its color bitmap.
    unsafe fn hicon_to_png(
        hicon: ::windows::Win32::UI::WindowsAndMessaging::HICON,
    ) -> Option<Vec<u8>> {
        use ::windows::Win32::Graphics::Gdi::{
            DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
        };
        use ::windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, ICONINFO};

        let mut info = ICONINFO::default();
        GetIconInfo(hicon, &mut info).ok()?;
        let color = info.hbmColor;
        let mask = info.hbmMask;

        let mut bmp = BITMAP::default();
        let got = GetObjectW(
            HGDIOBJ(color.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut _ as *mut core::ffi::c_void),
        );
        let width = bmp.bmWidth;
        let height = bmp.bmHeight;
        if got == 0 || width <= 0 || height <= 0 {
            let _ = DeleteObject(HGDIOBJ(color.0));
            let _ = DeleteObject(HGDIOBJ(mask.0));
            return None;
        }

        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = width;
        bmi.bmiHeader.biHeight = -height; // top-down rows
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;

        let mut buf = vec![0u8; (width * height * 4) as usize];
        let hdc = GetDC(None);
        let scan = GetDIBits(
            hdc,
            color,
            0,
            height as u32,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, hdc);
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        if scan == 0 {
            return None;
        }

        // GetDIBits yields BGRA; PNG wants RGBA.
        for px in buf.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }

        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().ok()?;
            writer.write_image_data(&buf).ok()?;
        }
        Some(out)
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;

    /// Collect `.app` bundles from each scan folder and its subfolders.
    pub fn discover(dirs: &[PathBuf]) -> Vec<AppRow> {
        let mut apps = Vec::new();
        for dir in dirs {
            for bundle in find_app_bundles(dir, MAX_APP_DEPTH) {
                match parse_app_bundle(&bundle) {
                    Ok(app) => apps.push(app),
                    Err(e) => tracing::debug!("app_indexer: skipping {}: {}", bundle.display(), e),
                }
            }
        }
        apps
    }

    fn parse_app_bundle(path: &std::path::Path) -> Result<AppRow, AppIndexError> {
        // Prefer the display name from Contents/Info.plist, falling back to the
        // bundle file stem when the plist is absent or unreadable.
        let file_stem = || {
            path.file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default()
        };
        let plist_path = path.join("Contents").join("Info.plist");
        // An unreadable plist falls back to the bundle name instead of
        // dropping the application.
        let name = plist::from_file::<_, plist::Value>(&plist_path)
            .ok()
            .and_then(|val| {
                let dict = val.as_dictionary()?;
                dict.get("CFBundleDisplayName")
                    .or_else(|| dict.get("CFBundleName"))
                    .and_then(|v| v.as_string())
                    .map(|s| s.to_string())
            })
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(file_stem);
        if name.is_empty() {
            return Err(AppIndexError::Parse("empty name".into()));
        }
        Ok(AppRow {
            id: 0,
            name,
            // Launched via `open <path>` at launch time.
            exec: path.to_string_lossy().to_string(),
            icon_path: extract_icon(path),
            platform: "macos".into(),
            source_path: path.to_string_lossy().to_string(),
        })
    }

    /// Target width, in pixels, for cached app icons. `.icns` bundles embed up to
    /// 1024px; that's needlessly large for a search-result icon and would exceed
    /// get_app_icon's 512 KB cap, so `sips` resizes it down before caching.
    const ICON_TARGET_PX: u32 = 128;

    /// Extract a `.app` bundle's icon via NSWorkspace, encode it as PNG, resize
    /// it to [`ICON_TARGET_PX`] with `sips`, cache it under the user's cache
    /// directory, and return that path. None on failure.
    fn extract_icon(path: &std::path::Path) -> Option<String> {
        use sha2::{Digest, Sha256};

        let cache_dir = dirs::cache_dir()?.join("synapt").join("app-icons");
        std::fs::create_dir_all(&cache_dir).ok()?;
        let digest = Sha256::digest(path.to_string_lossy().as_bytes());
        let out = cache_dir.join(format!("{:x}.png", digest));
        if super::is_cache_fresh(&out, path) {
            return Some(out.to_string_lossy().to_string());
        }

        super::ICONS_EXTRACTED.fetch_add(1, super::Ordering::Relaxed);

        // Preferred path: hand the bundle's own .icns straight to `sips`, so
        // the decode happens in a subprocess whose memory is reclaimed when it
        // exits. Going through NSWorkspace instead makes AppKit decode every
        // representation the .icns holds, up to 1024px, and NSWorkspace retains
        // the NSImages it hands out in a cache of its own, so a single scan
        // costs tens of megabytes per application that no autorelease pool can
        // reclaim.
        if let Some(icns) = icns_path(path) {
            if sips_convert(&icns, &out) {
                return Some(out.to_string_lossy().to_string());
            }
        }

        // Fallback for bundles that declare no icon file of their own: ask
        // AppKit, which at least yields the generic document icon.
        let png = icon_png_bytes(path)?;
        let tmp = cache_dir.join(format!("{:x}.src.png", digest));
        std::fs::write(&tmp, &png).ok()?;
        let converted = sips_convert(&tmp, &out);
        std::fs::remove_file(&tmp).ok();
        converted.then(|| out.to_string_lossy().to_string())
    }

    /// Locate a bundle's own icon file via `CFBundleIconFile`, if it declares one.
    fn icns_path(bundle: &std::path::Path) -> Option<std::path::PathBuf> {
        let plist_path = bundle.join("Contents").join("Info.plist");
        let value: plist::Value = plist::from_file(&plist_path).ok()?;
        let name = value.as_dictionary()?.get("CFBundleIconFile")?.as_string()?;
        let resources = bundle.join("Contents").join("Resources");
        // CFBundleIconFile is allowed to leave the extension off.
        let direct = resources.join(name);
        if direct.is_file() {
            return Some(direct);
        }
        let with_ext = resources.join(format!("{name}.icns"));
        with_ext.is_file().then_some(with_ext)
    }

    /// Resize `src` to [`ICON_TARGET_PX`] and write it to `dst` as a PNG.
    ///
    /// `sips` is Apple's own resampler, so this keeps colour space and bit depth
    /// handling correct without decoding the full-size source in this process.
    fn sips_convert(src: &std::path::Path, dst: &std::path::Path) -> bool {
        let status = std::process::Command::new("sips")
            .args(["-Z", &ICON_TARGET_PX.to_string(), "-s", "format", "png"])
            .arg(src)
            .arg("--out")
            .arg(dst)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        matches!(status, Ok(s) if s.success()) && dst.is_file()
    }

    /// Ask NSWorkspace for the file's icon and encode it as PNG via
    /// NSBitmapImageRep's own PNG encoder. None if any step fails.
    // The `objc` crate's `msg_send!`/`class!` macros expand a `cfg(feature = "cargo-clippy")`
    // check that clippy's stable check-cfg lint doesn't recognize; this is upstream, not ours.
    #[allow(unexpected_cfgs)]
    fn icon_png_bytes(path: &std::path::Path) -> Option<Vec<u8>> {
        use objc::rc::autoreleasepool;
        use objc::runtime::Object;
        use objc::{class, msg_send, sel, sel_impl};
        use std::ffi::CString;

        let path_str = path.to_str()?;
        let c_path = CString::new(path_str).ok()?;

        // Every object below is autoreleased, and this runs on a tokio worker
        // thread where AppKit keeps no ambient pool. Without an explicit one
        // nothing is ever drained, and the intermediate TIFF alone is tens of
        // megabytes per icon because it serialises every representation an
        // .icns holds, up to 1024px.
        autoreleasepool(|| unsafe {
            let ns_path: *mut Object =
                msg_send![class!(NSString), stringWithUTF8String: c_path.as_ptr()];
            if ns_path.is_null() {
                return None;
            }

            let workspace: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
            let icon: *mut Object = msg_send![workspace, iconForFile: ns_path];
            if icon.is_null() {
                return None;
            }

            let tiff: *mut Object = msg_send![icon, TIFFRepresentation];
            if tiff.is_null() {
                return None;
            }

            let bitmap: *mut Object =
                msg_send![class!(NSBitmapImageRep), imageRepWithData: tiff];
            if bitmap.is_null() {
                return None;
            }

            let empty_props: *mut Object = msg_send![class!(NSDictionary), dictionary];
            // NSBitmapImageFileTypePNG = 4.
            let png_data: *mut Object =
                msg_send![bitmap, representationUsingType: 4usize properties: empty_props];
            if png_data.is_null() {
                return None;
            }

            let length: usize = msg_send![png_data, length];
            if length == 0 {
                return None;
            }
            let bytes: *const u8 = msg_send![png_data, bytes];
            if bytes.is_null() {
                return None;
            }

            // Copied out before the pool drains and frees the NSData.
            Some(std::slice::from_raw_parts(bytes, length).to_vec())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty temporary folder for one test.
    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("synapt_{tag}_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn bundle(path: &Path) {
        std::fs::create_dir_all(path.join("Contents")).unwrap();
    }

    fn app(source_path: &str, name: &str) -> AppRow {
        AppRow {
            id: 0,
            name: name.to_string(),
            exec: source_path.to_string(),
            icon_path: None,
            platform: "macos".to_string(),
            source_path: source_path.to_string(),
        }
    }

    #[test]
    fn walk_finds_bundles_in_nested_folders() {
        let root = temp_root("walk_nested");
        bundle(&root.join("Top.app"));
        bundle(&root.join("Utilities").join("Terminal.app"));
        bundle(&root.join("Vendor").join("Suite").join("Tool.app"));

        let found = find_app_bundles(&root, MAX_APP_DEPTH);
        let names: Vec<_> = found
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names.len(), 3, "got {names:?}");
        assert!(names.contains(&"Terminal.app".to_string()));
        assert!(names.contains(&"Tool.app".to_string()));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn walk_does_not_descend_into_bundles() {
        let root = temp_root("walk_bundle");
        let outer = root.join("Outer.app");
        bundle(&outer);
        bundle(&outer.join("Contents").join("Helpers").join("Inner.app"));

        let found = find_app_bundles(&root, MAX_APP_DEPTH);
        assert_eq!(found, vec![outer]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn walk_stops_at_max_depth() {
        let root = temp_root("walk_depth");
        bundle(&root.join("a").join("b").join("c").join("d").join("Deep.app"));
        bundle(&root.join("a").join("b").join("c").join("Shallow.app"));

        let found = find_app_bundles(&root, MAX_APP_DEPTH);
        assert_eq!(found.len(), 1, "got {found:?}");
        assert!(found[0].ends_with("Shallow.app"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn missing_scan_folder_is_skipped() {
        let missing = std::env::temp_dir().join(format!("synapt_missing_{}", uuid::Uuid::new_v4()));
        assert!(find_app_bundles(&missing, MAX_APP_DEPTH).is_empty());
        assert!(existing_dirs(vec![missing]).is_empty());
    }

    #[test]
    fn macos_dirs_include_system_and_user_folders() {
        let dirs = macos_dirs(Some(Path::new("/Users/someone")));
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/Applications"),
                PathBuf::from("/Users/someone/Applications"),
                PathBuf::from("/System/Applications"),
            ]
        );
        assert_eq!(macos_dirs(None).len(), 2);
    }

    #[test]
    fn linux_extra_folders_are_used_only_when_present() {
        let root = temp_root("linux_root");
        let home = root.join("home").join(".local").join("share");
        let flatpak = root.join("var/lib/flatpak/exports/share/applications");
        std::fs::create_dir_all(&flatpak).unwrap();
        std::fs::create_dir_all(root.join("usr/share/applications")).unwrap();

        let candidates = linux_dirs(&root, Some(&home));
        assert_eq!(candidates.len(), 5);
        assert!(candidates.contains(&root.join("var/lib/snapd/desktop/applications")));
        assert!(candidates.contains(&home.join("flatpak/exports/share/applications")));

        let used = existing_dirs(candidates);
        assert_eq!(used, vec![root.join("usr/share/applications"), flatpak]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn windows_dirs_use_both_start_menus() {
        let dirs = windows_dirs(Some(Path::new("AppData")), Path::new("ProgramData"));
        assert_eq!(dirs.len(), 2);
        assert!(dirs[0].starts_with("AppData"));
        assert!(dirs[1].starts_with("ProgramData"));
        assert!(dirs.iter().all(|d| d.ends_with("Programs")));
    }

    #[test]
    fn scan_locations_mark_existence() {
        let locations = app_scan_locations();
        for loc in &locations {
            assert_eq!(loc.exists, Path::new(&loc.path).is_dir(), "{loc:?}");
        }
    }

    #[tokio::test]
    async fn sync_writes_only_when_something_changed() {
        let db = Db::open_in_memory().await.unwrap();
        let first = vec![app("/A/One.app", "One"), app("/A/Two.app", "Two")];

        assert!(db.sync_apps(&first).await.unwrap(), "first sync must write");
        assert!(!db.sync_apps(&first).await.unwrap(), "unchanged sync must not write");

        let ids_by_path = |rows: &[AppRow]| {
            rows.iter()
                .map(|a| (a.source_path.clone(), a.id))
                .collect::<std::collections::HashMap<_, _>>()
        };
        let ids_before = ids_by_path(&db.get_all_apps().await.unwrap());
        let renamed = vec![app("/A/One.app", "One Renamed"), app("/A/Two.app", "Two")];
        assert!(db.sync_apps(&renamed).await.unwrap());
        let rows = db.get_all_apps().await.unwrap();
        assert_eq!(ids_by_path(&rows), ids_before, "an update keeps row ids");
        assert!(rows.iter().any(|a| a.name == "One Renamed"));

        let removed = vec![app("/A/Two.app", "Two")];
        assert!(db.sync_apps(&removed).await.unwrap());
        let rows = db.get_all_apps().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(db.count_apps().await.unwrap(), 1);
        assert_eq!(rows[0].source_path, "/A/Two.app");
    }

    #[tokio::test]
    async fn run_app_scan_does_not_panic_without_app_dirs() {
        // run_app_scan must complete cleanly regardless of whether any platform
        // application directories exist on the test machine.
        let db = Db::open_in_memory().await.unwrap();
        let result = run_app_scan(&db).await;
        assert!(result.is_ok(), "app scan should not error: {result:?}");
    }
}
