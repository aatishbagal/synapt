//! Terminal-style path search: live directory listings for typed paths.
//!
//! Resolution rules (approved for 0.7.0):
//! - `~` and `~/...` start at the home folder; `C:\` and `C:/` start at a drive
//!   (Windows); `\\server\share` starts at a network share (Windows).
//! - An absolute `/a/...` resolves on the real filesystem first. When `a` does
//!   not exist there, it is matched case-insensitively against indexed folder
//!   names: indexed roots first, then any indexed folder with that name. The
//!   candidates are narrowed to those under which the rest of the typed
//!   directory path exists; one survivor is used, several are listed.
//! - Every directory segment resolves exactly, or else through a single
//!   case-insensitive match. `.` is ignored and `..` goes up one level,
//!   lexically. Only the last, partial segment is matched loosely.
//! - A quoted path (`"..."` or `'...'`) is an exact lookup: no folder-name
//!   matching and no loose matching. On Unix, `\ ` style escapes from pasted
//!   terminal paths are undone.
//!
//! The listing reads the directory on a blocking worker with a time budget, so
//! a huge folder never stalls the async runtime or the UI. This is a local Tauri
//! command only; it is not reachable from the peer protocol or the local API.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Time spent reading one directory before the listing is cut short.
pub const LIST_TIME_BUDGET: Duration = Duration::from_millis(300);

/// Most indexed folders considered when a leading segment is matched by name.
pub const ALIAS_CANDIDATE_LIMIT: usize = 50;

/// Which path rules apply: separators, roots and escapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathStyle {
    /// `/` separators, `\` escapes.
    Unix,
    /// `\` or `/` separators, drive letters and UNC shares.
    Windows,
}

impl PathStyle {
    /// The style of the platform this build runs on.
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            PathStyle::Windows
        } else {
            PathStyle::Unix
        }
    }

    /// The separator appended to directory completions.
    pub fn separator(self) -> char {
        match self {
            PathStyle::Unix => '/',
            PathStyle::Windows => '\\',
        }
    }

    fn is_separator(self, c: char) -> bool {
        match self {
            PathStyle::Unix => c == '/',
            PathStyle::Windows => c == '/' || c == '\\',
        }
    }
}

/// Where a typed path starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathRoot {
    /// A leading separator: `/` on Unix, the system drive's root on Windows.
    Absolute,
    /// `~`, the home folder.
    Home,
    /// A Windows drive such as `C:`.
    Drive(char),
    /// A Windows network share `\\server\share`.
    Unc { server: String, share: String },
}

/// A typed path split into its root, directory segments and trailing filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPath {
    /// Where the path starts.
    pub root: PathRoot,
    /// Directory segments after the root, with `.` and `..` already applied.
    pub dirs: Vec<String>,
    /// The last, partial segment; empty when the input ends in a separator.
    pub filter: String,
}

/// Strip a pasted path's surrounding quotes. Returns the inner text when the
/// input starts with `"` or `'`; a missing closing quote is accepted. On Unix
/// backslash escapes (`\ `, `\(`) are undone, as pasted from a terminal.
pub fn unquote(input: &str, style: PathStyle) -> Option<String> {
    let trimmed = input.trim();
    let quote = trimmed.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let inner = &trimmed[quote.len_utf8()..];
    let inner = inner.strip_suffix(quote).unwrap_or(inner);
    Some(match style {
        PathStyle::Unix => unescape_unix(inner),
        PathStyle::Windows => inner.to_string(),
    })
}

fn unescape_unix(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(next) => out.push(next),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether text looks like a path this module can resolve.
pub fn looks_like_path(text: &str, style: PathStyle) -> bool {
    parse_path(text, style).is_some()
}

/// Split typed input into root, directory segments and filter. Returns None
/// when the input does not start like a path.
pub fn parse_path(input: &str, style: PathStyle) -> Option<ParsedPath> {
    let text = input.trim_start().trim_end_matches(['\r', '\n']);
    let (root, rest) = split_root(text, style)?;

    let parts: Vec<&str> = rest.split(|c| style.is_separator(c)).collect();
    let (dir_parts, filter) = match parts.split_last() {
        Some((last, dirs)) => (dirs, (*last).to_string()),
        None => (&[][..], String::new()),
    };

    let mut dirs: Vec<String> = Vec::new();
    for part in dir_parts {
        match *part {
            "" | "." => {}
            ".." => {
                dirs.pop();
            }
            other => dirs.push(other.to_string()),
        }
    }
    // A trailing "." or ".." without a separator is still a navigation step.
    let filter = match filter.as_str() {
        "." => String::new(),
        ".." => {
            dirs.pop();
            String::new()
        }
        _ => filter,
    };
    Some(ParsedPath { root, dirs, filter })
}

fn split_root(text: &str, style: PathStyle) -> Option<(PathRoot, &str)> {
    if let Some(rest) = text.strip_prefix('~') {
        return match rest.chars().next() {
            None => Some((PathRoot::Home, "")),
            Some(c) if style.is_separator(c) => Some((PathRoot::Home, &rest[c.len_utf8()..])),
            Some(_) => None,
        };
    }
    if style == PathStyle::Windows {
        if let Some(rest) = text.strip_prefix(r"\\").or_else(|| text.strip_prefix("//")) {
            let mut parts = rest.splitn(3, |c| style.is_separator(c));
            let server = parts.next().filter(|s| !s.is_empty())?;
            let share = parts.next().filter(|s| !s.is_empty())?;
            let tail = parts.next().unwrap_or("");
            return Some((
                PathRoot::Unc { server: server.to_string(), share: share.to_string() },
                tail,
            ));
        }
        let mut chars = text.chars();
        if let (Some(letter), Some(':')) = (chars.next(), chars.next()) {
            if letter.is_ascii_alphabetic() {
                let rest = &text[2..];
                let rest = match rest.chars().next() {
                    Some(c) if style.is_separator(c) => &rest[1..],
                    _ => rest,
                };
                return Some((PathRoot::Drive(letter.to_ascii_uppercase()), rest));
            }
        }
    }
    let first = text.chars().next()?;
    if style.is_separator(first) {
        return Some((PathRoot::Absolute, &text[first.len_utf8()..]));
    }
    None
}

/// Why a listing could not be produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PathErrorKind {
    /// A typed folder does not exist.
    NotFound,
    /// A typed folder segment names a file.
    NotADirectory,
    /// The folder exists but cannot be read.
    PermissionDenied,
    /// Anything else, including input that is not a path.
    Other,
}

/// One step of the breadcrumb above the listing.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Crumb {
    /// Display name of the segment.
    pub name: String,
    /// Full path up to and including the segment.
    pub path: String,
    /// What the input becomes to list this folder; ends in a separator and
    /// keeps a typed `~`.
    pub completion: String,
}

/// One row of a listing.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PathEntry {
    /// File or folder name.
    pub name: String,
    /// Full path.
    pub path: String,
    /// True for folders, including symlinks that point at folders.
    pub is_dir: bool,
    /// Dot files on Unix; hidden-attribute or dot files on Windows.
    pub is_hidden: bool,
    /// What the input becomes when this row is chosen; folders end in a separator.
    pub completion: String,
}

/// The answer to one `list_path_entries` call.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PathListing {
    /// The input exactly as received, so the UI can drop stale answers.
    pub input: String,
    /// The folder being listed. When `error` is set, the deepest typed folder
    /// that did resolve, so the UI can offer it.
    pub resolved_dir: Option<String>,
    /// The folder above `resolved_dir`.
    pub parent: Option<String>,
    /// What the input becomes to list `parent`; ends in a separator.
    pub parent_completion: Option<String>,
    /// Segments of `resolved_dir`, each with its full path.
    pub breadcrumb: Vec<Crumb>,
    /// Matching rows, at most the limit.
    pub entries: Vec<PathEntry>,
    /// Matching rows before the limit was applied.
    pub total: usize,
    /// Whether rows were left out by the limit or the time budget.
    pub truncated: bool,
    /// Whether the input was a quoted exact-path lookup.
    pub exact: bool,
    /// Whether several indexed folders matched and are listed for the user to pick.
    pub ambiguous: bool,
    /// Why nothing could be listed.
    pub error: Option<PathErrorKind>,
    /// The typed segment that could not be resolved, when `error` comes from one.
    pub failed_segment: Option<String>,
}

impl PathListing {
    fn empty(input: &str) -> Self {
        Self {
            input: input.to_string(),
            resolved_dir: None,
            parent: None,
            parent_completion: None,
            breadcrumb: Vec::new(),
            entries: Vec::new(),
            total: 0,
            truncated: false,
            exact: false,
            ambiguous: false,
            error: None,
            failed_segment: None,
        }
    }

    fn failed(input: &str, kind: PathErrorKind) -> Self {
        Self { error: Some(kind), ..Self::empty(input) }
    }
}

/// Everything a listing needs besides the input.
#[derive(Debug, Clone)]
pub struct ListContext {
    /// Path rules to apply.
    pub style: PathStyle,
    /// The user's home folder.
    pub home: Option<PathBuf>,
    /// What a bare leading separator means: `/` on Unix, the system drive's root on Windows.
    pub system_root: PathBuf,
    /// Whether hidden entries are listed without a leading dot in the filter.
    pub include_hidden: bool,
    /// Most entries to return.
    pub limit: usize,
    /// Time allowed for reading one directory.
    pub time_budget: Duration,
}

impl ListContext {
    /// The context for this machine.
    pub fn for_platform(include_hidden: bool, limit: usize) -> Self {
        let system_root = if cfg!(target_os = "windows") {
            let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
            PathBuf::from(format!("{drive}\\"))
        } else {
            PathBuf::from("/")
        };
        Self {
            style: PathStyle::current(),
            home: dirs::home_dir(),
            system_root,
            include_hidden,
            limit: limit.max(1),
            time_budget: LIST_TIME_BUDGET,
        }
    }
}

/// An indexed folder whose name matched the first typed segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasCandidate {
    /// Full path of the folder.
    pub path: PathBuf,
    /// Whether it is one of the folders the user added to the index.
    pub is_root: bool,
}

/// What the async layer must look up before the listing can finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// List this folder (blocking work only).
    Ready,
    /// The first segment is not a real folder at the root; look it up by name.
    NeedsAlias(String),
}

/// Decide whether the input needs an indexed-folder lookup. Blocking (one stat).
pub fn plan(parsed: &ParsedPath, ctx: &ListContext) -> Plan {
    if parsed.root != PathRoot::Absolute {
        return Plan::Ready;
    }
    let Some(first) = parsed.dirs.first() else {
        return Plan::Ready;
    };
    match resolve_segment(&ctx.system_root, first) {
        Err(ResolveError::NotFound) => Plan::NeedsAlias(first.clone()),
        _ => Plan::Ready,
    }
}

/// Order alias candidates: indexed roots first, then by usage score (higher
/// first), then shallower paths, then by path for a stable order.
pub fn order_candidates(candidates: &mut [AliasCandidate], usage: &HashMap<String, f64>) {
    candidates.sort_by(|a, b| {
        let ua = usage.get(&a.path.to_string_lossy().to_string()).copied().unwrap_or(0.0);
        let ub = usage.get(&b.path.to_string_lossy().to_string()).copied().unwrap_or(0.0);
        b.is_root
            .cmp(&a.is_root)
            .then(ub.partial_cmp(&ua).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.path.components().count().cmp(&b.path.components().count()))
            .then(a.path.cmp(&b.path))
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolveError {
    NotFound,
    NotADirectory,
    PermissionDenied,
}

impl From<ResolveError> for PathErrorKind {
    fn from(e: ResolveError) -> Self {
        match e {
            ResolveError::NotFound => PathErrorKind::NotFound,
            ResolveError::NotADirectory => PathErrorKind::NotADirectory,
            ResolveError::PermissionDenied => PathErrorKind::PermissionDenied,
        }
    }
}

fn io_kind(e: &std::io::Error) -> PathErrorKind {
    match e.kind() {
        std::io::ErrorKind::NotFound => PathErrorKind::NotFound,
        std::io::ErrorKind::PermissionDenied => PathErrorKind::PermissionDenied,
        _ => PathErrorKind::Other,
    }
}

/// Resolve one directory segment: exact name first, then a single
/// case-insensitive match. Several case-insensitive matches count as not found.
fn resolve_segment(dir: &Path, segment: &str) -> Result<PathBuf, ResolveError> {
    let exact = dir.join(segment);
    match std::fs::metadata(&exact) {
        Ok(meta) if meta.is_dir() => return Ok(exact),
        Ok(_) => return Err(ResolveError::NotADirectory),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(ResolveError::PermissionDenied)
        }
        Err(_) => {}
    }
    let wanted = segment.to_lowercase();
    let entries = std::fs::read_dir(dir).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => ResolveError::PermissionDenied,
        _ => ResolveError::NotFound,
    })?;
    let mut found: Option<PathBuf> = None;
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().to_lowercase() == wanted {
            if found.is_some() {
                return Err(ResolveError::NotFound);
            }
            found = Some(entry.path());
        }
    }
    let path = found.ok_or(ResolveError::NotFound)?;
    if std::fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false) {
        Ok(path)
    } else {
        Err(ResolveError::NotADirectory)
    }
}

/// Why a typed folder path stopped resolving, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolveFailure {
    kind: ResolveError,
    /// The deepest folder that did resolve.
    deepest: PathBuf,
    /// The segment that failed under `deepest`.
    segment: String,
}

fn resolve_all(base: PathBuf, segments: &[String]) -> Result<PathBuf, ResolveFailure> {
    segments.iter().try_fold(base, |dir, seg| {
        resolve_segment(&dir, seg).map_err(|kind| ResolveFailure {
            kind,
            deepest: dir.clone(),
            segment: seg.clone(),
        })
    })
}

/// A failed listing that still names the folder it reached and the segment
/// it could not resolve.
fn failed_at(input: &str, failure: ResolveFailure, root: &PathRoot, ctx: &ListContext) -> PathListing {
    PathListing {
        error: Some(failure.kind.into()),
        failed_segment: Some(failure.segment),
        ..framed(input, &failure.deepest, root, ctx)
    }
}

fn root_path(root: &PathRoot, ctx: &ListContext) -> Option<PathBuf> {
    match root {
        PathRoot::Absolute => Some(ctx.system_root.clone()),
        PathRoot::Home => ctx.home.clone(),
        PathRoot::Drive(letter) => Some(PathBuf::from(format!("{letter}:\\"))),
        PathRoot::Unc { server, share } => Some(PathBuf::from(format!(r"\\{server}\{share}\"))),
    }
}

/// Build a listing. Blocking: call from a worker thread. `aliases` holds the
/// indexed folders matching the first segment when [`plan`] asked for them.
pub fn list(input: &str, ctx: &ListContext, aliases: Option<Vec<AliasCandidate>>) -> PathListing {
    if let Some(inner) = unquote(input, ctx.style) {
        return list_exact(input, &inner, ctx);
    }
    let Some(parsed) = parse_path(input, ctx.style) else {
        return PathListing::failed(input, PathErrorKind::Other);
    };
    let Some(root) = root_path(&parsed.root, ctx) else {
        return PathListing::failed(input, PathErrorKind::NotFound);
    };

    let resolved = match aliases {
        Some(candidates) if !parsed.dirs.is_empty() => {
            let rest = &parsed.dirs[1..];
            let mut first_failure: Option<ResolveFailure> = None;
            let mut survivors: Vec<PathBuf> = Vec::new();
            for candidate in candidates.into_iter().take(ALIAS_CANDIDATE_LIMIT) {
                match resolve_all(candidate.path, rest) {
                    Ok(dir) => survivors.push(dir),
                    Err(failure) => {
                        first_failure.get_or_insert(failure);
                    }
                }
            }
            match survivors.len() {
                // No indexed folder has that name: the first segment is what failed.
                0 => Err(first_failure.unwrap_or(ResolveFailure {
                    kind: ResolveError::NotFound,
                    deepest: root.clone(),
                    segment: parsed.dirs[0].clone(),
                })),
                1 => Ok(survivors.remove(0)),
                _ => return ambiguous_listing(input, survivors, &parsed.filter, ctx),
            }
        }
        _ => resolve_all(root, &parsed.dirs),
    };
    let dir = match resolved {
        Ok(dir) => dir,
        Err(failure) => return failed_at(input, failure, &parsed.root, ctx),
    };

    // The full typed path names a file: show it as the single entry.
    if !parsed.filter.is_empty() {
        let candidate = dir.join(&parsed.filter);
        if let Ok(meta) = std::fs::metadata(&candidate) {
            if meta.is_file() {
                let mut listing = framed(input, &dir, &parsed.root, ctx);
                listing.entries = vec![entry_for(&candidate, false, &parsed.root, ctx)];
                listing.total = 1;
                return listing;
            }
        }
    }
    read_listing(input, &dir, &parsed.filter, &parsed.root, ctx)
}

/// Quoted input: the path must exist exactly as typed (after `~`).
fn list_exact(input: &str, inner: &str, ctx: &ListContext) -> PathListing {
    let Some(parsed) = parse_path(inner, ctx.style) else {
        return PathListing { exact: true, ..PathListing::failed(input, PathErrorKind::Other) };
    };
    let Some(root) = root_path(&parsed.root, ctx) else {
        return PathListing { exact: true, ..PathListing::failed(input, PathErrorKind::NotFound) };
    };
    let mut full = parsed.dirs.iter().fold(root, |p, seg| p.join(seg));
    if !parsed.filter.is_empty() {
        full = full.join(&parsed.filter);
    }
    let meta = match std::fs::metadata(&full) {
        Ok(meta) => meta,
        Err(e) => return PathListing { exact: true, ..PathListing::failed(input, io_kind(&e)) },
    };
    let mut listing = if meta.is_dir() {
        let mut listing = read_listing(input, &full, "", &parsed.root, ctx);
        if listing.error.is_none() {
            // The folder itself comes first, then what is inside it.
            listing.entries.insert(0, entry_for(&full, true, &parsed.root, ctx));
            listing.entries.truncate(ctx.limit);
            listing.total += 1;
        }
        listing
    } else {
        let parent = full.parent().map(Path::to_path_buf).unwrap_or_else(|| full.clone());
        let mut listing = framed(input, &parent, &parsed.root, ctx);
        listing.entries = vec![entry_for(&full, false, &parsed.root, ctx)];
        listing.total = 1;
        listing
    };
    listing.exact = true;
    listing
}

fn ambiguous_listing(input: &str, dirs: Vec<PathBuf>, filter: &str, ctx: &ListContext) -> PathListing {
    let total = dirs.len();
    let entries = dirs
        .iter()
        .take(ctx.limit)
        .map(|dir| {
            let mut entry = entry_for(dir, true, &PathRoot::Absolute, ctx);
            entry.name = dir.to_string_lossy().to_string();
            entry.completion.push_str(filter);
            entry
        })
        .collect();
    PathListing {
        entries,
        total,
        truncated: total > ctx.limit,
        ambiguous: true,
        ..PathListing::empty(input)
    }
}

/// A listing with the folder, parent and breadcrumb filled in.
fn framed(input: &str, dir: &Path, root: &PathRoot, ctx: &ListContext) -> PathListing {
    let parent = dir.parent();
    PathListing {
        resolved_dir: Some(dir.to_string_lossy().to_string()),
        parent: parent.map(|p| p.to_string_lossy().to_string()),
        parent_completion: parent.map(|p| completion_for(p, true, root, ctx)),
        breadcrumb: breadcrumb(dir, root, ctx),
        ..PathListing::empty(input)
    }
}

fn breadcrumb(dir: &Path, root: &PathRoot, ctx: &ListContext) -> Vec<Crumb> {
    let mut crumbs: Vec<Crumb> = dir
        .ancestors()
        .map(|p| Crumb {
            name: p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.to_string_lossy().to_string()),
            path: p.to_string_lossy().to_string(),
            completion: completion_for(p, true, root, ctx),
        })
        .collect();
    crumbs.reverse();
    crumbs
}

/// The completion for a path, keeping a typed `~` in front of home paths.
fn completion_for(path: &Path, is_dir: bool, root: &PathRoot, ctx: &ListContext) -> String {
    let sep = ctx.style.separator();
    let mut text = match (root, &ctx.home) {
        (PathRoot::Home, Some(home)) => match path.strip_prefix(home) {
            Ok(rel) if rel.as_os_str().is_empty() => "~".to_string(),
            Ok(rel) => format!("~{sep}{}", rel.to_string_lossy()),
            Err(_) => path.to_string_lossy().to_string(),
        },
        _ => path.to_string_lossy().to_string(),
    };
    if is_dir && !text.ends_with(sep) {
        text.push(sep);
    }
    text
}

fn entry_for(path: &Path, is_dir: bool, root: &PathRoot, ctx: &ListContext) -> PathEntry {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string());
    PathEntry {
        is_hidden: name.starts_with('.'),
        completion: completion_for(path, is_dir, root, ctx),
        path: path.to_string_lossy().to_string(),
        name,
        is_dir,
    }
}

#[cfg(windows)]
fn has_hidden_attribute(entry: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    entry.metadata().map(|m| m.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0).unwrap_or(false)
}

#[cfg(not(windows))]
fn has_hidden_attribute(_entry: &std::fs::DirEntry) -> bool {
    false
}

/// How well a name matches the filter: 0 prefix, 1 contains, None no match.
fn match_rank(name_lower: &str, filter_lower: &str) -> Option<u8> {
    if filter_lower.is_empty() || name_lower.starts_with(filter_lower) {
        Some(0)
    } else if name_lower.contains(filter_lower) {
        Some(1)
    } else {
        None
    }
}

fn read_listing(input: &str, dir: &Path, filter: &str, root: &PathRoot, ctx: &ListContext) -> PathListing {
    let mut listing = framed(input, dir, root, ctx);
    let reader = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) => {
            listing.error = Some(io_kind(&e));
            return listing;
        }
    };
    let filter_lower = filter.to_lowercase();
    let show_hidden = ctx.include_hidden || filter.starts_with('.');
    let started = Instant::now();

    let mut matches: Vec<(u8, PathEntry, String)> = Vec::new();
    for (count, entry) in reader.flatten().enumerate() {
        if count % 256 == 0 && started.elapsed() > ctx.time_budget {
            listing.truncated = true;
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let name_lower = name.to_lowercase();
        let Some(rank) = match_rank(&name_lower, &filter_lower) else {
            continue;
        };
        let is_hidden = name.starts_with('.') || has_hidden_attribute(&entry);
        if is_hidden && !show_hidden {
            continue;
        }
        let path = entry.path();
        let is_dir = match entry.file_type() {
            Ok(ft) if ft.is_symlink() => std::fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false),
            Ok(ft) => ft.is_dir(),
            Err(_) => false,
        };
        let row = PathEntry {
            completion: completion_for(&path, is_dir, root, ctx),
            path: path.to_string_lossy().to_string(),
            name,
            is_dir,
            is_hidden,
        };
        matches.push((rank, row, name_lower));
    }

    matches.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(b.1.is_dir.cmp(&a.1.is_dir))
            .then(a.2.cmp(&b.2))
            .then(a.1.name.cmp(&b.1.name))
    });
    listing.total = matches.len();
    if matches.len() > ctx.limit {
        listing.truncated = true;
    }
    listing.entries = matches.into_iter().take(ctx.limit).map(|(_, row, _)| row).collect();
    listing
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty temporary folder for one test.
    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("synapt-pathlist-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn touch(path: &Path) {
        std::fs::write(path, b"x").expect("write file");
    }

    fn ctx_with(root: &Path) -> ListContext {
        ListContext {
            style: PathStyle::Unix,
            home: Some(root.to_path_buf()),
            system_root: root.to_path_buf(),
            include_hidden: false,
            limit: 50,
            time_budget: LIST_TIME_BUDGET,
        }
    }

    fn names(listing: &PathListing) -> Vec<String> {
        listing.entries.iter().map(|e| e.name.clone()).collect()
    }

    #[test]
    fn parses_unix_paths() {
        let p = parse_path("/docs/something/halfwo", PathStyle::Unix).expect("parse");
        assert_eq!(p.root, PathRoot::Absolute);
        assert_eq!(p.dirs, vec!["docs", "something"]);
        assert_eq!(p.filter, "halfwo");

        let trailing = parse_path("/docs/", PathStyle::Unix).expect("parse");
        assert_eq!(trailing.dirs, vec!["docs"]);
        assert_eq!(trailing.filter, "");

        let home = parse_path("~/Doc", PathStyle::Unix).expect("parse");
        assert_eq!(home.root, PathRoot::Home);
        assert_eq!(home.filter, "Doc");
        assert_eq!(parse_path("~", PathStyle::Unix).map(|p| p.root), Some(PathRoot::Home));

        assert!(parse_path("~user/x", PathStyle::Unix).is_none());
        assert!(parse_path("docs/x", PathStyle::Unix).is_none());
        assert!(parse_path("C:\\x", PathStyle::Unix).is_none());
    }

    #[test]
    fn dot_segments_are_applied_lexically() {
        let p = parse_path("/a/./b/../c//d", PathStyle::Unix).expect("parse");
        assert_eq!(p.dirs, vec!["a", "c"]);
        assert_eq!(p.filter, "d");
        let up = parse_path("/a/b/..", PathStyle::Unix).expect("parse");
        assert_eq!(up.dirs, vec!["a"]);
        assert_eq!(up.filter, "");
        let above_root = parse_path("/../../x", PathStyle::Unix).expect("parse");
        assert!(above_root.dirs.is_empty());
        assert_eq!(above_root.filter, "x");
    }

    #[test]
    fn parses_windows_paths_with_both_separators() {
        let p = parse_path(r"c:\Users\me/Docu", PathStyle::Windows).expect("parse");
        assert_eq!(p.root, PathRoot::Drive('C'));
        assert_eq!(p.dirs, vec!["Users", "me"]);
        assert_eq!(p.filter, "Docu");

        let bare = parse_path("D:", PathStyle::Windows).expect("parse");
        assert_eq!(bare.root, PathRoot::Drive('D'));
        assert!(bare.dirs.is_empty());

        let unc = parse_path(r"\\nas\media\films\", PathStyle::Windows).expect("parse");
        assert_eq!(unc.root, PathRoot::Unc { server: "nas".into(), share: "media".into() });
        assert_eq!(unc.dirs, vec!["films"]);
        assert_eq!(unc.filter, "");

        let abs = parse_path(r"\docs\x", PathStyle::Windows).expect("parse");
        assert_eq!(abs.root, PathRoot::Absolute);
        let home = parse_path(r"~\Desktop\a", PathStyle::Windows).expect("parse");
        assert_eq!(home.root, PathRoot::Home);
        assert_eq!(home.dirs, vec!["Desktop"]);

        assert!(parse_path(r"\\nas", PathStyle::Windows).is_none());
        assert!(parse_path("1:/x", PathStyle::Windows).is_none());
    }

    #[test]
    fn unquotes_pasted_paths() {
        assert_eq!(
            unquote(r#""C:\Users\me\My File.txt""#, PathStyle::Windows).as_deref(),
            Some(r"C:\Users\me\My File.txt")
        );
        assert_eq!(unquote("'/tmp/a b", PathStyle::Unix).as_deref(), Some("/tmp/a b"));
        assert_eq!(
            unquote(r#""/Users/me/My\ File\(1\).txt""#, PathStyle::Unix).as_deref(),
            Some("/Users/me/My File(1).txt")
        );
        assert_eq!(unquote("/plain", PathStyle::Unix), None);
        assert!(looks_like_path(r"C:\x", PathStyle::Windows));
        assert!(!looks_like_path("report final", PathStyle::Unix));
    }

    #[test]
    fn empty_filter_lists_everything_dirs_first() {
        let root = temp_dir("empty");
        std::fs::create_dir(root.join("beta")).expect("mkdir");
        touch(&root.join("alpha.txt"));
        touch(&root.join("Gamma.md"));
        let listing = list("/", &ctx_with(&root), None);
        assert_eq!(listing.error, None);
        assert_eq!(names(&listing), vec!["beta", "alpha.txt", "Gamma.md"]);
        assert_eq!(listing.total, 3);
        assert!(listing.entries[0].completion.ends_with('/'));
        assert!(!listing.entries[1].completion.ends_with('/'));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn prefix_matches_before_contains_matches() {
        let root = temp_dir("rank");
        touch(&root.join("my-report.txt"));
        touch(&root.join("Report.pdf"));
        std::fs::create_dir(root.join("reports")).expect("mkdir");
        touch(&root.join("unrelated.txt"));
        let listing = list("/rep", &ctx_with(&root), None);
        assert_eq!(names(&listing), vec!["reports", "Report.pdf", "my-report.txt"]);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn hidden_entries_need_setting_or_dot_filter() {
        let root = temp_dir("hidden");
        touch(&root.join(".secret"));
        touch(&root.join("visible"));
        let ctx = ctx_with(&root);
        assert_eq!(names(&list("/", &ctx, None)), vec!["visible"]);
        assert_eq!(names(&list("/.se", &ctx, None)), vec![".secret"]);
        let shown = ListContext { include_hidden: true, ..ctx };
        assert_eq!(names(&list("/", &shown, None)), vec![".secret", "visible"]);
        std::fs::remove_dir_all(root).ok();
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_directory_counts_as_directory() {
        let root = temp_dir("symlink");
        std::fs::create_dir(root.join("real")).expect("mkdir");
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).expect("symlink");
        touch(&root.join("real").join("inside.txt"));
        let listing = list("/li", &ctx_with(&root), None);
        assert_eq!(listing.entries.len(), 1);
        assert!(listing.entries[0].is_dir);
        let through = list("/link/", &ctx_with(&root), None);
        assert_eq!(names(&through), vec!["inside.txt"]);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn missing_directory_and_file_segment_errors() {
        let root = temp_dir("missing");
        touch(&root.join("file.txt"));
        let ctx = ctx_with(&root);
        assert_eq!(list("/nope/", &ctx, None).error, Some(PathErrorKind::NotFound));
        assert_eq!(list("/file.txt/x", &ctx, None).error, Some(PathErrorKind::NotADirectory));
        assert_eq!(list("not a path", &ctx, None).error, Some(PathErrorKind::Other));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn file_path_returns_single_entry() {
        let root = temp_dir("file");
        touch(&root.join("notes.txt"));
        touch(&root.join("notes.txt.bak"));
        let listing = list("/notes.txt", &ctx_with(&root), None);
        assert_eq!(names(&listing), vec!["notes.txt"]);
        assert_eq!(listing.total, 1);
        assert!(!listing.entries[0].is_dir);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn trailing_separator_lists_inside_and_case_insensitive_segments_resolve() {
        let root = temp_dir("trailing");
        std::fs::create_dir(root.join("Documents")).expect("mkdir");
        touch(&root.join("Documents").join("a.txt"));
        let ctx = ctx_with(&root);
        assert_eq!(names(&list("/Documents/", &ctx, None)), vec!["a.txt"]);
        let lower = list("/documents/", &ctx, None);
        assert_eq!(names(&lower), vec!["a.txt"]);
        // Case-insensitive filesystems accept the typed case directly.
        assert!(lower
            .resolved_dir
            .as_deref()
            .is_some_and(|d| d.to_lowercase().ends_with("documents")));
        let crumbs = &lower.breadcrumb;
        assert_eq!(crumbs.last().map(|c| c.name.to_lowercase()), Some("documents".to_string()));
        assert_eq!(lower.parent.as_deref(), root.to_str());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn home_completions_keep_the_tilde() {
        let root = temp_dir("home");
        std::fs::create_dir(root.join("Desktop")).expect("mkdir");
        let listing = list("~/De", &ctx_with(&root), None);
        assert_eq!(listing.entries[0].completion, "~/Desktop/");
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn stale_answers_echo_their_input() {
        let root = temp_dir("echo");
        let ctx = ctx_with(&root);
        assert_eq!(list("/a", &ctx, None).input, "/a");
        assert_eq!(list("/ab", &ctx, None).input, "/ab");
        assert_eq!(list("\"/x\"", &ctx, None).input, "\"/x\"");
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn limit_truncates_and_reports_total() {
        let root = temp_dir("limit");
        for i in 0..10 {
            touch(&root.join(format!("f{i}")));
        }
        let ctx = ListContext { limit: 3, ..ctx_with(&root) };
        let listing = list("/", &ctx, None);
        assert_eq!(listing.entries.len(), 3);
        assert_eq!(listing.total, 10);
        assert!(listing.truncated);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn thousands_of_entries_finish_quickly() {
        let root = temp_dir("big");
        for i in 0..5000 {
            touch(&root.join(format!("file-{i:05}.txt")));
        }
        let ctx = ctx_with(&root);
        let started = Instant::now();
        let listing = list("/file-04", &ctx, None);
        let elapsed = started.elapsed();
        assert_eq!(listing.total, 1000);
        assert_eq!(listing.entries.len(), 50);
        assert!(elapsed < Duration::from_secs(2), "took {elapsed:?}");
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn plan_asks_for_alias_only_when_first_segment_is_missing() {
        let root = temp_dir("plan");
        std::fs::create_dir(root.join("real")).expect("mkdir");
        let ctx = ctx_with(&root);
        let real = parse_path("/real/x", PathStyle::Unix).expect("parse");
        assert_eq!(plan(&real, &ctx), Plan::Ready);
        let alias = parse_path("/docs/x", PathStyle::Unix).expect("parse");
        assert_eq!(plan(&alias, &ctx), Plan::NeedsAlias("docs".into()));
        let home = parse_path("~/docs/x", PathStyle::Unix).expect("parse");
        assert_eq!(plan(&home, &ctx), Plan::Ready);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn alias_resolves_single_candidate_and_narrows_by_later_segments() {
        let root = temp_dir("alias");
        let one = root.join("work").join("docs");
        let two = root.join("home").join("docs");
        std::fs::create_dir_all(one.join("something")).expect("mkdir");
        std::fs::create_dir_all(&two).expect("mkdir");
        touch(&one.join("something").join("halfway.md"));
        let ctx = ctx_with(&root);
        let candidates = vec![
            AliasCandidate { path: two.clone(), is_root: false },
            AliasCandidate { path: one.clone(), is_root: false },
        ];
        // Only `one` has `something`, so it is chosen without asking.
        let listing = list("/docs/something/halfwa", &ctx, Some(candidates.clone()));
        assert_eq!(names(&listing), vec!["halfway.md"]);
        assert!(!listing.ambiguous);

        // Both match `/docs/`, so both are listed to pick from.
        let both = list("/docs/", &ctx, Some(candidates));
        assert!(both.ambiguous);
        assert_eq!(both.entries.len(), 2);
        assert!(both.entries.iter().all(|e| e.is_dir && e.completion.ends_with('/')));

        let none = list("/docs/missing/", &ctx, Some(vec![AliasCandidate { path: two.clone(), is_root: false }]));
        assert_eq!(none.error, Some(PathErrorKind::NotFound));
        // The failure names the missing segment under the candidate that resolved.
        assert_eq!(none.failed_segment.as_deref(), Some("missing"));
        assert_eq!(none.resolved_dir.as_deref(), two.to_str());

        // No indexed folder with that name: the first segment is the one that failed.
        let unknown = list("/nothing/", &ctx, Some(Vec::new()));
        assert_eq!(unknown.error, Some(PathErrorKind::NotFound));
        assert_eq!(unknown.failed_segment.as_deref(), Some("nothing"));
        assert_eq!(unknown.resolved_dir.as_deref(), root.to_str());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn failures_report_the_deepest_folder_and_the_failed_segment() {
        let root = temp_dir("failure");
        std::fs::create_dir_all(root.join("a").join("b")).expect("mkdir");
        touch(&root.join("a").join("file.txt"));
        let ctx = ctx_with(&root);

        let missing = list("/a/b/nope/x", &ctx, None);
        assert_eq!(missing.error, Some(PathErrorKind::NotFound));
        assert_eq!(missing.failed_segment.as_deref(), Some("nope"));
        assert!(missing.resolved_dir.as_deref().is_some_and(|d| d.ends_with("b")));
        assert!(missing.entries.is_empty());

        let file = list("/a/file.txt/", &ctx, None);
        assert_eq!(file.error, Some(PathErrorKind::NotADirectory));
        assert_eq!(file.failed_segment.as_deref(), Some("file.txt"));

        // A successful listing has no failed segment.
        assert_eq!(list("/a/", &ctx, None).failed_segment, None);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn crumbs_and_parent_carry_completions_that_keep_the_tilde() {
        let root = temp_dir("crumbs");
        std::fs::create_dir_all(root.join("Docs").join("Work")).expect("mkdir");
        let ctx = ctx_with(&root);

        let home = list("~/Docs/Work/", &ctx, None);
        assert_eq!(home.parent_completion.as_deref(), Some("~/Docs/"));
        let tail: Vec<&str> = home.breadcrumb.iter().rev().take(3).map(|c| c.completion.as_str()).collect();
        assert_eq!(tail, vec!["~/Docs/Work/", "~/Docs/", "~/"]);
        assert!(home.breadcrumb.iter().all(|c| c.completion.ends_with('/')));

        let abs = list("/Docs/", &ctx, None);
        let expected = format!("{}/", root.to_string_lossy());
        assert_eq!(abs.parent_completion.as_deref(), Some(expected.as_str()));
        assert_eq!(abs.breadcrumb.first().map(|c| c.completion.as_str()), Some("/"));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn candidates_order_roots_then_usage_then_depth() {
        let mut c = vec![
            AliasCandidate { path: PathBuf::from("/a/b/c/docs"), is_root: false },
            AliasCandidate { path: PathBuf::from("/x/docs"), is_root: false },
            AliasCandidate { path: PathBuf::from("/deep/y/z/docs"), is_root: true },
            AliasCandidate { path: PathBuf::from("/m/docs"), is_root: false },
        ];
        let mut usage = HashMap::new();
        usage.insert("/a/b/c/docs".to_string(), 5.0);
        order_candidates(&mut c, &usage);
        let order: Vec<_> = c.iter().map(|c| c.path.to_string_lossy().to_string()).collect();
        assert_eq!(order, vec!["/deep/y/z/docs", "/a/b/c/docs", "/m/docs", "/x/docs"]);
    }

    #[test]
    fn quoted_exact_file_and_folder() {
        let root = temp_dir("exact");
        std::fs::create_dir(root.join("My Folder")).expect("mkdir");
        touch(&root.join("My Folder").join("a b.txt"));
        touch(&root.join("My Folder").join("c.txt"));
        let ctx = ctx_with(&root);

        let file = list("\"/My Folder/a b.txt\"", &ctx, None);
        assert!(file.exact);
        assert_eq!(names(&file), vec!["a b.txt"]);

        let escaped = list(r"'/My\ Folder/a\ b.txt'", &ctx, None);
        assert_eq!(names(&escaped), vec!["a b.txt"]);

        let folder = list("\"/My Folder\"", &ctx, None);
        assert_eq!(names(&folder), vec!["My Folder", "a b.txt", "c.txt"]);
        assert!(folder.entries[0].is_dir);

        // Exact means exact: a partial name is not completed.
        let partial = list("\"/My Folder/a b\"", &ctx, None);
        assert_eq!(partial.error, Some(PathErrorKind::NotFound));
        assert!(partial.exact);
        std::fs::remove_dir_all(root).ok();
    }
}
