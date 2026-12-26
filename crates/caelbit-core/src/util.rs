use std::fmt;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

/// Shared progress/cancel flag for long jobs (scans, pointer scans).
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
    stage: Mutex<String>,
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_stage(&self, s: &str) {
        *self.stage.lock().unwrap() = s.to_string();
    }
    pub fn stage(&self) -> String {
        self.stage.lock().unwrap().clone()
    }
    pub fn set_total(&self, n: u64) {
        self.total.store(n, Ordering::Relaxed);
        self.done.store(0, Ordering::Relaxed);
    }
    pub fn add(&self, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
    }
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }
    pub fn total(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }
    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// Parse a hex number as used in addresses and offsets: "1A2B", "0x1A2B", "-0x10".
pub fn parse_hex_i64(text: &str) -> Option<i64> {
    let t = text.trim();
    let (neg, body) = match t.strip_prefix('-') {
        Some(r) => (true, r.trim()),
        None => (false, t.strip_prefix('+').unwrap_or(t).trim()),
    };
    let body = body
        .strip_prefix("0x")
        .or_else(|| body.strip_prefix("0X"))
        .unwrap_or(body);
    if body.is_empty() || !body.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u64::from_str_radix(body, 16).ok()? as i64;
    Some(if neg { v.wrapping_neg() } else { v })
}

/// "0x1A2B" style formatting for addresses.
pub fn hex(v: u64) -> String {
    format!("0x{:X}", v)
}

/// Signed hex: "0x10" / "-0x8".
pub fn shex(v: i64) -> String {
    if v < 0 {
        format!("-0x{:X}", (v as i128).unsigned_abs())
    } else {
        format!("0x{:X}", v)
    }
}

#[cfg(unix)]
pub(crate) fn pread(f: &std::fs::File, buf: &mut [u8], off: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.read_exact_at(buf, off)
}

#[cfg(unix)]
pub(crate) fn pwrite(f: &std::fs::File, buf: &[u8], off: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.write_all_at(buf, off)
}

#[cfg(windows)]
pub(crate) fn pread(f: &std::fs::File, buf: &mut [u8], mut off: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut pos = 0;
    while pos < buf.len() {
        let n = f.seek_read(&mut buf[pos..], off)?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        pos += n;
        off += n as u64;
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn pwrite(f: &std::fs::File, buf: &[u8], mut off: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut pos = 0;
    while pos < buf.len() {
        let n = f.seek_write(&buf[pos..], off)?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        pos += n;
        off += n as u64;
    }
    Ok(())
}

fn is_verbatim_drive_suffix(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\'
}

/// Strips a local Windows verbatim drive prefix (`\\?\C:\...`) while preserving
/// `\\?\UNC\...`, `\\?\GLOBALROOT\...`, `\\?\Volume{...}\...`, and any other non-drive verbatim paths.
pub fn strip_verbatim_str(path: &Path) -> String {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        if is_verbatim_drive_suffix(rest) {
            return rest.to_string();
        }
    }
    s.into_owned()
}

/// Returns a `PathBuf` with any local Windows verbatim drive prefix (`\\?\C:\...`) removed.
pub fn strip_verbatim(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        if is_verbatim_drive_suffix(rest) {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

/// Platform-aware path equality: case-insensitive on Windows, exact on Unix.
pub fn paths_equal(a: &Path, b: &Path) -> bool {
    if cfg!(target_os = "windows") {
        strip_verbatim_str(a).eq_ignore_ascii_case(&strip_verbatim_str(b))
    } else {
        a == b
    }
}

/// Lexically collapses `.` and `Normal + ..` segments without touching the filesystem.
pub fn lexical_normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Returns `true` if `raw` is a UNC share, Win32 device namespace, NT object path,
/// or non-drive verbatim path. Only `\\?\<ASCII-alpha>:\...` is allowed among `\\...` prefixes.
pub fn is_unc_or_device_path_str(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        return !is_verbatim_drive_suffix(rest);
    }
    let norm = trimmed.replace('/', "\\");
    let bytes = norm.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'\\' && bytes[1] == b'\\' {
        return true;
    }
    if norm.starts_with(r"\??\") {
        return true;
    }
    false
}

/// Returns `true` if any `Normal` path component contains `:` (NTFS alternate data streams).
pub fn has_ntfs_ads_colon(path: &Path) -> bool {
    path.components().any(|c| match c {
        Component::Normal(seg) => seg.to_string_lossy().contains(':'),
        _ => false,
    })
}

/// Returns `true` if `name` is a Windows reserved device filename (with or without extension,
/// trailing spaces/dots, or stream suffix).
pub fn is_windows_reserved_name(name: &str) -> bool {
    let trimmed = name.trim_end_matches([' ', '.']);
    if trimmed.is_empty() {
        return true;
    }
    let before_stream = trimmed.split(':').next().unwrap_or(trimmed);
    let stem = before_stream
        .split('.')
        .next()
        .unwrap_or(before_stream)
        .trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "CLOCK$"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Returns `true` if any `Normal` path segment is a Windows reserved device name.
pub fn has_windows_reserved_component(path: &Path) -> bool {
    path.components().any(|c| match c {
        Component::Normal(seg) => is_windows_reserved_name(&seg.to_string_lossy()),
        _ => false,
    })
}

#[cfg(any(target_os = "windows", test))]
fn is_allowed_windows_reparse_tag(tag: u32) -> bool {
    const IO_REPARSE_TAG_WOF: u32 = 0x8000_0017;
    const IO_REPARSE_TAG_CLOUD: u32 = 0x9000_001A;
    const IO_REPARSE_TAG_CLOUD_MASK: u32 = 0x0000_F000;
    tag == IO_REPARSE_TAG_WOF || (tag & !IO_REPARSE_TAG_CLOUD_MASK) == IO_REPARSE_TAG_CLOUD
}

#[cfg(any(target_os = "windows", test))]
fn normalize_windows_find_query(s: &str) -> Option<String> {
    let (prefix, rest) = if let Some(after) = s.strip_prefix(r"\\?\") {
        let b = after.as_bytes();
        if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
            return None;
        }
        (r"\\?\", after)
    } else {
        ("", s)
    };
    let trimmed = rest.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() || trimmed.contains('*') || trimmed.contains('?') {
        return None;
    }
    let b = trimmed.as_bytes();
    if b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return Some(format!("{prefix}{trimmed}\\"));
    }
    Some(format!("{prefix}{trimmed}"))
}

#[cfg(target_os = "windows")]
fn windows_reparse_tag(path: &Path) -> Option<u32> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW};
    let s = path.to_string_lossy();
    let query = normalize_windows_find_query(&s)?;
    let wide: Vec<u16> = query.encode_utf16().chain(std::iter::once(0)).collect();
    let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return None;
    }
    unsafe {
        FindClose(handle);
    }
    Some(data.dwReserved0)
}

/// Returns `true` if `path`/`meta` is a symbolic link or a disallowed Windows reparse point.
///
/// On Windows, allows ONLY Microsoft cloud placeholder tags (`IO_REPARSE_TAG_CLOUD*`) and NTFS
/// transparent compression (`IO_REPARSE_TAG_WOF`), failing closed on unknown/unreadable tags.
#[cfg(target_os = "windows")]
pub fn is_symlink_or_reparse_path(path: &Path, meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    if meta.file_type().is_symlink() {
        return true;
    }
    if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return match windows_reparse_tag(path) {
            Some(tag) => !is_allowed_windows_reparse_tag(tag),
            None => true,
        };
    }
    false
}

/// Returns `true` if `meta` is a symbolic link.
#[cfg(not(target_os = "windows"))]
pub fn is_symlink_or_reparse_path(_path: &Path, meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Checks whether `path` or any of its ancestor components is a symlink/junction whose target
/// (including multi-hop chains up to 8 hops) resolves to a UNC or raw device path.
pub fn symlink_targets_unc(path: &Path) -> bool {
    let mut remaining_hops = 8usize;
    if path_components_target_unc(path, &mut remaining_hops) {
        return true;
    }
    let raw = path.to_string_lossy();
    if !raw.starts_with(r"\\?\")
        && path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        let normalized = lexical_normalize_path(path);
        if normalized != path {
            let mut norm_hops = 8usize;
            if path_components_target_unc(&normalized, &mut norm_hops) {
                return true;
            }
        }
    }
    false
}

fn path_components_target_unc(path: &Path, remaining_hops: &mut usize) -> bool {
    if is_unc_or_device_path_str(&path.to_string_lossy()) {
        return true;
    }
    let mut prefix = PathBuf::new();
    for comp in path.components() {
        prefix.push(comp.as_os_str());
        if matches!(comp, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&prefix) else {
            return false;
        };
        if !is_symlink_or_reparse_path(&prefix, &meta) {
            continue;
        }
        let Ok(target) = std::fs::read_link(&prefix) else {
            return true;
        };
        if is_unc_or_device_path_str(&target.to_string_lossy()) {
            return true;
        }
        if *remaining_hops == 0 {
            return true;
        }
        *remaining_hops -= 1;
        let resolved = if target.is_absolute() {
            target
        } else if let Some(parent) = prefix.parent() {
            parent.join(target)
        } else {
            target
        };
        if is_unc_or_device_path_str(&resolved.to_string_lossy()) {
            return true;
        }
        if path_components_target_unc(&resolved, remaining_hops) {
            return true;
        }
        let resolved_raw = resolved.to_string_lossy();
        if !resolved_raw.starts_with(r"\\?\")
            && resolved
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        {
            let norm_resolved = lexical_normalize_path(&resolved);
            if norm_resolved != resolved
                && path_components_target_unc(&norm_resolved, remaining_hops)
            {
                return true;
            }
        }
        prefix = resolved;
    }
    false
}

/// Checks whether any path component strictly below `base` down to `target` is a symlink or
/// Windows reparse point. Returns `false` if `target` is not lexically beneath `base`.
pub fn has_relative_symlink_component(base: &Path, target: &Path) -> bool {
    let Ok(rel) = target.strip_prefix(base) else {
        return false;
    };
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        cur.push(comp.as_os_str());
        if let Ok(meta) = std::fs::symlink_metadata(&cur) {
            if is_symlink_or_reparse_path(&cur, &meta) {
                return true;
            }
        }
    }
    false
}

/// Opens a local file for reading without following a trailing symbolic link on Unix (`O_NOFOLLOW`).
pub fn open_nofollow(path: &Path) -> io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(all(
            target_os = "linux",
            any(
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "powerpc",
                target_arch = "powerpc64"
            )
        ))]
        const O_NOFOLLOW: i32 = 0o100000;
        #[cfg(all(
            target_os = "linux",
            any(
                target_arch = "mips",
                target_arch = "mips64",
                target_arch = "sparc",
                target_arch = "sparc64"
            )
        ))]
        const O_NOFOLLOW: i32 = 0x20000;
        #[cfg(all(
            target_os = "linux",
            not(any(
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "powerpc",
                target_arch = "powerpc64",
                target_arch = "mips",
                target_arch = "mips64",
                target_arch = "sparc",
                target_arch = "sparc64"
            ))
        ))]
        const O_NOFOLLOW: i32 = 0o400000;
        #[cfg(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        const O_NOFOLLOW: i32 = 0x0100;
        opts.custom_flags(O_NOFOLLOW);
    }
    opts.open(path)
}

/// Validates that `path` is not a UNC or raw device path both before and after canonicalization.
pub fn canonical_local_path(path: &Path) -> Result<PathBuf, PathBuf> {
    if is_unc_or_device_path_str(&path.to_string_lossy()) || symlink_targets_unc(path) {
        return Err(path.to_path_buf());
    }
    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if is_unc_or_device_path_str(&canon.to_string_lossy()) {
        return Err(canon);
    }
    let clean = strip_verbatim(&canon);
    if is_unc_or_device_path_str(&clean.to_string_lossy()) {
        return Err(clean);
    }
    Ok(clean)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalFileError {
    InvalidPath(String),
    UncBlocked(PathBuf),
    SymlinkBlocked(PathBuf),
    NotFound(PathBuf),
    NotAFile(PathBuf),
    Io(String),
}

impl fmt::Display for LocalFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LocalFileError::InvalidPath(msg) => f.write_str(msg),
            LocalFileError::UncBlocked(_) => f.write_str("UNC and raw device paths are blocked."),
            LocalFileError::SymlinkBlocked(_) => {
                f.write_str("Refusing to follow symbolic link or reparse point.")
            }
            LocalFileError::NotFound(_) => f.write_str("File not found."),
            LocalFileError::NotAFile(_) => f.write_str("Path is not a regular file."),
            LocalFileError::Io(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for LocalFileError {}

impl From<LocalFileError> for io::Error {
    fn from(err: LocalFileError) -> Self {
        match err {
            LocalFileError::InvalidPath(msg) => io::Error::new(io::ErrorKind::InvalidInput, msg),
            LocalFileError::UncBlocked(_) | LocalFileError::SymlinkBlocked(_) => {
                io::Error::new(io::ErrorKind::PermissionDenied, err.to_string())
            }
            LocalFileError::NotFound(_) => io::Error::new(io::ErrorKind::NotFound, err.to_string()),
            LocalFileError::NotAFile(_) => {
                io::Error::new(io::ErrorKind::InvalidInput, err.to_string())
            }
            LocalFileError::Io(msg) => io::Error::other(msg),
        }
    }
}

/// Validates a local regular file pre-open (rejecting UNC/device paths, NTFS ADS colons,
/// Windows reserved names, symlinks/disallowed reparse points, and non-regular files).
pub fn validate_local_read_file(path: &Path) -> Result<PathBuf, LocalFileError> {
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() || raw.contains('\0') {
        return Err(LocalFileError::InvalidPath("Invalid file path.".into()));
    }
    if is_unc_or_device_path_str(&raw) {
        return Err(LocalFileError::UncBlocked(path.to_path_buf()));
    }
    if has_ntfs_ads_colon(path) {
        return Err(LocalFileError::InvalidPath(
            "NTFS alternate data stream paths are not allowed.".into(),
        ));
    }
    if has_windows_reserved_component(path) {
        return Err(LocalFileError::InvalidPath(
            "Invalid or reserved file name.".into(),
        ));
    }
    if symlink_targets_unc(path) {
        return Err(LocalFileError::UncBlocked(path.to_path_buf()));
    }
    let pre_meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(LocalFileError::NotFound(path.to_path_buf()));
        }
        Err(e) => return Err(LocalFileError::Io(e.to_string())),
    };
    if is_symlink_or_reparse_path(path, &pre_meta) {
        return Err(LocalFileError::SymlinkBlocked(path.to_path_buf()));
    }
    if !pre_meta.file_type().is_file() {
        return Err(LocalFileError::NotAFile(path.to_path_buf()));
    }
    let canon = std::fs::canonicalize(path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            LocalFileError::NotFound(path.to_path_buf())
        } else {
            LocalFileError::Io(e.to_string())
        }
    })?;
    if is_unc_or_device_path_str(&canon.to_string_lossy()) {
        return Err(LocalFileError::UncBlocked(canon));
    }
    let clean = strip_verbatim(&canon);
    if is_unc_or_device_path_str(&clean.to_string_lossy()) {
        return Err(LocalFileError::UncBlocked(clean));
    }
    let clean_meta = std::fs::symlink_metadata(&clean).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            LocalFileError::NotFound(clean.clone())
        } else {
            LocalFileError::Io(e.to_string())
        }
    })?;
    if is_symlink_or_reparse_path(&clean, &clean_meta) {
        return Err(LocalFileError::SymlinkBlocked(clean));
    }
    if !clean_meta.file_type().is_file() {
        return Err(LocalFileError::NotAFile(clean));
    }
    Ok(clean)
}

/// Validates and opens a verified local regular file (with `O_NOFOLLOW` on Unix).
pub fn open_verified_local_file(path: &Path) -> io::Result<std::fs::File> {
    let clean = validate_local_read_file(path).map_err(io::Error::from)?;
    let file = open_nofollow(&clean)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Opened handle is not a regular file.",
        ));
    }
    Ok(file)
}

fn has_invalid_filename_chars(name: &str) -> bool {
    name.chars().any(|c| {
        c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    })
}

fn check_existing_target_safety(final_target: &Path, canon_parent: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(final_target) {
        Ok(meta) => {
            if is_symlink_or_reparse_path(final_target, &meta) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Refusing to save through a symbolic link or reparse point.",
                ));
            }
            if !meta.file_type().is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Save target exists and is not a regular file.",
                ));
            }
            let raw_canon_target = std::fs::canonicalize(final_target)?;
            if is_unc_or_device_path_str(&raw_canon_target.to_string_lossy()) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Save target resolves to a blocked UNC or device path.",
                ));
            }
            let canon_target = strip_verbatim(&raw_canon_target);
            if is_unc_or_device_path_str(&canon_target.to_string_lossy()) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Save target resolves to a blocked UNC or device path.",
                ));
            }
            match canon_target.parent() {
                Some(p) if paths_equal(p, canon_parent) => Ok(()),
                _ => Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Save target resolves outside its parent directory.",
                )),
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Validates a local write target path before creating/replacing a file.
pub fn validate_local_write_target(path: &Path) -> io::Result<PathBuf> {
    let raw_str = path.to_string_lossy();
    if raw_str.trim().is_empty() || raw_str.contains('\0') || raw_str.ends_with(['/', '\\']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid save path.",
        ));
    }
    if is_unc_or_device_path_str(&raw_str) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "For security, saving to UNC or raw device paths is blocked.",
        ));
    }
    if has_ntfs_ads_colon(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "NTFS alternate data stream paths are not allowed.",
        ));
    }
    if has_windows_reserved_component(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid or reserved file name.",
        ));
    }
    let Some(file_name_os) = path.file_name() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Save path must include a file name.",
        ));
    };
    let mut comps = path.components();
    if !matches!(comps.next_back(), Some(Component::Normal(_))) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Save path must end with a normal file name.",
        ));
    }
    let file_name = file_name_os
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Non-UTF-8 file name."))?;
    if file_name.is_empty()
        || has_invalid_filename_chars(file_name)
        || file_name.ends_with(['.', ' '])
        || is_windows_reserved_name(file_name)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid or reserved file name.",
        ));
    }
    if symlink_targets_unc(path) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Refusing to save through a symlink pointing to a UNC or device path.",
        ));
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_symlink_or_reparse_path(path, &meta) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Refusing to save through a symbolic link or reparse point.",
                ));
            }
            if !meta.file_type().is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Save target exists and is not a regular file.",
                ));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    if is_unc_or_device_path_str(&parent.to_string_lossy()) || symlink_targets_unc(parent) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "For security, saving to UNC or raw device paths is blocked.",
        ));
    }
    let raw_canon_parent = std::fs::canonicalize(parent)?;
    if is_unc_or_device_path_str(&raw_canon_parent.to_string_lossy()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Parent directory resolves to a blocked UNC or device path.",
        ));
    }
    let canon_parent = strip_verbatim(&raw_canon_parent);
    if is_unc_or_device_path_str(&canon_parent.to_string_lossy()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Parent directory resolves to a blocked UNC or device path.",
        ));
    }
    if !canon_parent.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Parent directory does not exist.",
        ));
    }
    let final_target = canon_parent.join(file_name_os);
    check_existing_target_safety(&final_target, &canon_parent)?;
    Ok(final_target)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
}

/// Detects the dominant line ending in raw file bytes.
pub fn detect_line_ending_bytes(bytes: &[u8]) -> LineEnding {
    let mut crlf = 0usize;
    let mut lf = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            crlf += 1;
            i += 2;
        } else if bytes[i] == b'\n' {
            lf += 1;
            i += 1;
        } else {
            i += 1;
        }
    }
    if crlf > 0 && crlf >= lf {
        LineEnding::CrLf
    } else {
        LineEnding::Lf
    }
}

/// Normalizes `\r\n` and bare `\r` line endings to `\n`.
pub fn normalize_line_endings_lf(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Encodes `content` with the requested line ending and optional UTF-8 BOM.
pub fn encode_text_bytes(content: &str, line_ending: LineEnding, has_bom: bool) -> Vec<u8> {
    let lf = normalize_line_endings_lf(content);
    let body = match line_ending {
        LineEnding::Lf => lf,
        LineEnding::CrLf => {
            let mut out = String::with_capacity(lf.len() + lf.matches('\n').count());
            for ch in lf.chars() {
                if ch == '\n' {
                    out.push('\r');
                }
                out.push(ch);
            }
            out
        }
    };
    let mut bytes = Vec::with_capacity(body.len() + if has_bom { 3 } else { 0 });
    if has_bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

/// Atomically writes `bytes` to `path` via a unique same-directory temporary file,
/// `sync_all`, and atomic `persist` (unlinking the temp file on any error).
pub fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let clean_target = validate_local_write_target(path)?;
    let canon_parent = clean_target
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Missing parent directory."))?;
    #[cfg(unix)]
    let existing_perms = std::fs::symlink_metadata(&clean_target)
        .ok()
        .map(|m| m.permissions());

    let mut tmp = tempfile::NamedTempFile::new_in(canon_parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    #[cfg(unix)]
    if let Some(perms) = existing_perms {
        let _ = tmp.as_file().set_permissions(perms);
    }
    tmp.persist(&clean_target).map_err(|e| e.error)?;
    #[cfg(unix)]
    if let Ok(dir) = std::fs::File::open(canon_parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn hex_parse() {
        assert_eq!(parse_hex_i64("1A"), Some(0x1A));
        assert_eq!(parse_hex_i64("0x1a"), Some(0x1A));
        assert_eq!(parse_hex_i64("-0x8"), Some(-8));
        assert_eq!(parse_hex_i64(" +10 "), Some(0x10));
        assert_eq!(parse_hex_i64("xyz"), None);
        assert_eq!(parse_hex_i64(""), None);
        assert_eq!(shex(-8), "-0x8");
        assert_eq!(shex(0x18), "0x18");
    }

    #[test]
    fn unc_device_ads_and_reserved_name_checks() {
        for bad in [
            r"\\server\share\table.toml",
            "//server/share/table.toml",
            r"/\server\share\table.toml",
            r"\/server/share/table.toml",
            r"\\.\PhysicalDrive0",
            r"\\.\C:\tables\a.toml",
            r"\??\C:\tables\a.toml",
            "/??/C:/tables/a.toml",
            r"\\?\UNC\server\share\a.toml",
            r"\\?\GLOBALROOT\Device\Mup\a",
            r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\a.toml",
            "//?/C:/tables/a.toml",
        ] {
            assert!(is_unc_or_device_path_str(bad), "should block {bad}");
            assert!(validate_local_read_file(Path::new(bad)).is_err(), "{bad}");
            assert!(
                validate_local_write_target(Path::new(bad)).is_err(),
                "{bad}"
            );
        }

        assert!(!is_unc_or_device_path_str(r"\\?\C:\tables\a.toml"));
        assert!(!is_unc_or_device_path_str(r"C:\tables\a.toml"));
        assert!(!is_unc_or_device_path_str("relative/script.rhai"));

        for ads in [
            "table.toml:Zone.Identifier",
            r"dir:stream\file.toml",
            "dir:stream/file.toml",
            "foo.md:$DATA",
        ] {
            assert!(has_ntfs_ads_colon(Path::new(ads)), "ADS expected for {ads}");
            assert!(validate_local_read_file(Path::new(ads)).is_err(), "{ads}");
            assert!(
                validate_local_write_target(Path::new(ads)).is_err(),
                "{ads}"
            );
        }
        #[cfg(windows)]
        assert!(!has_ntfs_ads_colon(Path::new(r"C:\tables\game.toml")));
        #[cfg(unix)]
        assert!(!has_ntfs_ads_colon(Path::new("/tables/game.toml")));
        assert!(!has_ntfs_ads_colon(Path::new("tables/game.toml")));

        for reserved in [
            "CON",
            "nul.toml",
            "COM1 .txt",
            "LPT9:stream",
            "CONIN$",
            "CONOUT$.toml",
            "CLOCK$.rhai",
            "aux.md",
            "prn",
            "...",
            "   ",
        ] {
            assert!(
                is_windows_reserved_name(reserved),
                "reserved expected for {reserved}"
            );
        }
        assert!(!is_windows_reserved_name("normal.toml"));
        assert!(!is_windows_reserved_name(".gitignore"));
        assert!(!is_windows_reserved_name("com0.toml"));
    }

    #[test]
    fn windows_reparse_tag_allowlist_and_find_query() {
        assert!(is_allowed_windows_reparse_tag(0x8000_0017));
        assert!(is_allowed_windows_reparse_tag(0x9000_001A));
        assert!(is_allowed_windows_reparse_tag(0x9000_101A));
        assert!(is_allowed_windows_reparse_tag(0x9000_F01A));

        assert!(!is_allowed_windows_reparse_tag(0xA000_000C));
        assert!(!is_allowed_windows_reparse_tag(0xA000_0003));
        assert!(!is_allowed_windows_reparse_tag(0x8000_000A));
        assert!(!is_allowed_windows_reparse_tag(0x8000_0014));
        assert!(!is_allowed_windows_reparse_tag(0x8000_001B));
        assert!(!is_allowed_windows_reparse_tag(0x1234_5678));

        assert_eq!(
            normalize_windows_find_query(r"\\?\C:\Docs\OneDrive\"),
            Some(r"\\?\C:\Docs\OneDrive".to_string())
        );
        assert_eq!(
            normalize_windows_find_query(r"\\?\C:\"),
            Some(r"\\?\C:\".to_string())
        );
        assert_eq!(
            normalize_windows_find_query(r"\\?\UNC\server\share\a.toml"),
            None
        );
        assert_eq!(normalize_windows_find_query(r"C:\docs\*.toml"), None);
    }

    #[test]
    fn strip_verbatim_and_lexical_normalize() {
        let verbatim = Path::new(r"\\?\C:\docs\table.toml");
        assert_eq!(strip_verbatim_str(verbatim), r"C:\docs\table.toml");
        assert_eq!(
            strip_verbatim(verbatim),
            PathBuf::from(r"C:\docs\table.toml")
        );

        let unc = Path::new(r"\\?\UNC\server\share\table.toml");
        assert_eq!(strip_verbatim(unc), unc);

        #[cfg(target_os = "windows")]
        assert_eq!(
            lexical_normalize_path(Path::new(r"C:\docs\missing\..\real\a.toml")),
            PathBuf::from(r"C:\docs\real\a.toml")
        );
        #[cfg(not(target_os = "windows"))]
        assert_eq!(
            lexical_normalize_path(Path::new("/docs/missing/../real/a.toml")),
            PathBuf::from("/docs/real/a.toml")
        );
    }

    #[test]
    fn line_ending_and_atomic_write_roundtrip() {
        assert_eq!(detect_line_ending_bytes(b"a\nb\n"), LineEnding::Lf);
        assert_eq!(detect_line_ending_bytes(b"a\r\nb\r\n"), LineEnding::CrLf);
        assert_eq!(detect_line_ending_bytes(b"a\r\nb\nc\n"), LineEnding::Lf);
        assert_eq!(detect_line_ending_bytes(b"single"), LineEnding::Lf);

        let crlf_bom = encode_text_bytes("a\nb\n", LineEnding::CrLf, true);
        assert_eq!(crlf_bom, b"\xEF\xBB\xBFa\r\nb\r\n");

        let dir = TempDir::new().unwrap();
        let target = dir.path().join("out.toml");
        atomic_write_bytes(&target, &crlf_bom).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), crlf_bom);
        let opened = open_verified_local_file(&target).unwrap();
        assert!(opened.metadata().unwrap().is_file());

        // Relative filename with empty parent() must resolve against `.` cleanly.
        let rel_target = validate_local_write_target(Path::new("out.toml")).unwrap();
        assert_eq!(rel_target.file_name().unwrap(), "out.toml");
    }

    #[test]
    fn validate_read_and_write_reject_dirs_empty_nul_and_symlinks() {
        let dir = TempDir::new().unwrap();
        let sub = dir.path().join("subdir");
        std::fs::create_dir(&sub).unwrap();

        assert!(validate_local_read_file(Path::new("")).is_err());
        assert!(validate_local_read_file(Path::new("   ")).is_err());
        assert!(validate_local_read_file(Path::new("a\0b.toml")).is_err());
        assert!(validate_local_read_file(&sub).is_err());
        assert!(validate_local_write_target(&sub).is_err());
        assert!(validate_local_write_target(&dir.path().join("CON.toml")).is_err());
        assert!(validate_local_write_target(&dir.path().join("trailing/")).is_err());
        assert!(validate_local_write_target(&dir.path().join("bad.")).is_err());
        assert!(validate_local_write_target(&dir.path().join("bad ")).is_err());

        let real = dir.path().join("real.toml");
        std::fs::write(&real, b"format = 1\n").unwrap();
        let link = dir.path().join("link.toml");

        #[cfg(unix)]
        let created = std::os::unix::fs::symlink(&real, &link).is_ok();
        #[cfg(windows)]
        let created = std::os::windows::fs::symlink_file(&real, &link).is_ok();

        if created {
            assert!(matches!(
                validate_local_read_file(&link),
                Err(LocalFileError::SymlinkBlocked(_))
            ));
            assert!(open_verified_local_file(&link).is_err());
            assert_eq!(
                validate_local_write_target(&link).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn atomic_write_cleans_temp_file_on_readonly_rename_failure() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("locked.toml");
        std::fs::write(&target, b"original").unwrap();
        let mut perms = std::fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&target, perms).unwrap();

        let err = atomic_write_bytes(&target, b"updated").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read(&target).unwrap(), b"original");

        let mut entries: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();
        assert_eq!(entries, ["locked.toml"], "temp files leaked: {entries:?}");

        let mut perms = std::fs::metadata(&target).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = std::fs::set_permissions(&target, perms);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_preserves_mode_and_open_nofollow_rejects_symlink() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("perms.toml");
        std::fs::write(&target, b"old").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        atomic_write_bytes(&target, b"new").unwrap();
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);

        let link = dir.path().join("sym.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(open_nofollow(&target).is_ok());
        assert!(open_nofollow(&link).is_err());
    }
}
