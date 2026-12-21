//! Extended filesystem operations (`fs_*` ops) for Rendrix.
//!
//! Security guarantees:
//! - Every path resolves through [`validate_path`], preserving `DomHost::fs_allowed` canonical
//!   directory containment and dangling-symlink rejection.
//! - Archive extraction (ZIP/TAR) rejects absolute paths, `..` traversal segments, null bytes,
//!   Windows drive prefixes, symlinks/hardlinks, and decompression bombs.
//! - All native handles (streams, locks, mmaps, temp files, directory watchers) belong to the
//!   session's [`FsState`] and are released deterministically on explicit close or session drop.

use crate::engine_trait::Val;
use crate::host::{base64_decode, base64_encode, Permissions};
use crate::lifetime::Lifetime;
use flate2::read::{DeflateDecoder, GzDecoder, GzEncoder};
use flate2::write::DeflateEncoder;
use flate2::Compression;
use memmap2::Mmap;
use serde_json::{json, Value};
use sha1::Digest as _;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_CHUNK_BYTES: usize = 16 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 10_000;
const MAX_WATCHERS: usize = 64;

enum OpenMode {
    Read,
    Write,
    Append,
}

struct FileHandle {
    file: File,
    _mode: OpenMode,
}

struct WatcherHandle {
    stop: Arc<AtomicBool>,
}

impl Drop for WatcherHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Session-owned state for extended filesystem resources.
pub struct FsState {
    next_id: u32,
    handles: HashMap<u32, FileHandle>,
    locks: HashMap<u32, File>,
    mmaps: HashMap<u32, (Mmap, PathBuf)>,
    watchers: HashMap<u32, WatcherHandle>,
    cancels: HashMap<u32, Arc<AtomicBool>>,
    temp_paths: Vec<PathBuf>,
    event_tx: Sender<Value>,
    event_rx: Receiver<Value>,
}

impl Default for FsState {
    fn default() -> Self {
        Self::new()
    }
}

impl FsState {
    pub fn new() -> Self {
        let (event_tx, event_rx) = channel();
        Self {
            next_id: 1,
            handles: HashMap::new(),
            locks: HashMap::new(),
            mmaps: HashMap::new(),
            watchers: HashMap::new(),
            cancels: HashMap::new(),
            temp_paths: Vec::new(),
            event_tx,
            event_rx,
        }
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    pub fn counts(&self) -> Value {
        json!({
            "handles": self.handles.len(),
            "locks": self.locks.len(),
            "mmaps": self.mmaps.len(),
            "watchers": self.watchers.len(),
            "tempPaths": self.temp_paths.len(),
        })
    }

    pub fn drain_events(&self) -> Vec<Value> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn cleanup_temp(&mut self) -> usize {
        let mut removed = 0;
        for p in self.temp_paths.drain(..) {
            if p.is_dir() {
                if fs::remove_dir_all(&p).is_ok() {
                    removed += 1;
                }
            } else if p.exists() && fs::remove_file(&p).is_ok() {
                removed += 1;
            }
        }
        removed
    }
}

impl Drop for FsState {
    fn drop(&mut self) {
        for (_, w) in self.watchers.drain() {
            w.stop.store(true, Ordering::Relaxed);
        }
        for (_, c) in self.cancels.drain() {
            c.store(true, Ordering::Relaxed);
        }
        for (_, f) in self.locks.drain() {
            let _ = f.unlock();
        }
        self.handles.clear();
        self.mmaps.clear();
        let _ = self.cleanup_temp();
    }
}

/// Canonicalize `path` and verify it lies inside one of `roots`, rejecting dangling symlinks.
pub fn validate_path(roots: &[PathBuf], path: &str) -> Option<PathBuf> {
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    let resolved = match fs::canonicalize(path) {
        Ok(canon) => canon,
        Err(_) => {
            if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
                return None;
            }
            let pb = PathBuf::from(path);
            let name = pb.file_name()?;
            let parent = match pb.parent() {
                Some(d) if !d.as_os_str().is_empty() => d,
                _ => Path::new("."),
            };
            fs::canonicalize(parent).ok()?.join(name)
        }
    };
    roots
        .iter()
        .any(|root| fs::canonicalize(root).map(|r| resolved.starts_with(r)).unwrap_or(false))
        .then_some(resolved)
}

/// Ensure an archive entry path is relative and cannot escape `dest`.
pub fn safe_archive_entry_path(dest: &Path, entry: &str) -> Result<PathBuf, String> {
    if entry.is_empty() || entry.contains('\0') || entry.contains('\\') {
        return Err(format!("unsafe archive entry path '{entry}'"));
    }
    let p = Path::new(entry);
    if p.is_absolute() {
        return Err(format!("archive entry '{entry}' must be relative"));
    }
    let mut out = dest.to_path_buf();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.len() >= 2 && s.as_bytes()[1] == b':' {
                    return Err(format!("archive entry '{entry}' contains a drive prefix"));
                }
                out.push(seg);
            }
            Component::CurDir => {}
            _ => return Err(format!("archive entry '{entry}' escapes destination directory")),
        }
    }
    Ok(out)
}

fn s(args: &[Val], i: usize) -> &str {
    args.get(i).and_then(|v| v.as_str()).unwrap_or("")
}

fn num(args: &[Val], i: usize) -> f64 {
    args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0)
}

fn bool_arg(args: &[Val], i: usize) -> bool {
    args.get(i).is_some_and(|v| v.as_bool())
}

fn sys_time_ms(t: std::io::Result<SystemTime>) -> Option<f64> {
    t.ok().and_then(|x| x.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs_f64() * 1000.0)
}

fn meta_json(m: &fs::Metadata) -> Value {
    let ft = m.file_type();
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        m.permissions().mode()
    };
    #[cfg(not(unix))]
    let mode: u32 = if m.permissions().readonly() { 0o444 } else { 0o644 };
    json!({
        "size": m.len(),
        "isFile": ft.is_file(),
        "isDirectory": ft.is_dir(),
        "isSymlink": ft.is_symlink(),
        "readonly": m.permissions().readonly(),
        "mode": mode,
        "mtimeMs": sys_time_ms(m.modified()),
        "atimeMs": sys_time_ms(m.accessed()),
        "ctimeMs": sys_time_ms(m.created()),
    })
}

fn require_read(perms: &Permissions, path: &str) -> Result<PathBuf, String> {
    validate_path(&perms.fs_read, path).ok_or_else(|| "filesystem read is not permitted for this path".to_string())
}

fn require_write(perms: &Permissions, path: &str) -> Result<PathBuf, String> {
    validate_path(&perms.fs_write, path).ok_or_else(|| "filesystem write is not permitted for this path".to_string())
}

/// Write `data` atomically by creating a sibling temp file, fsyncing, and renaming into place.
pub fn write_atomic(target: &Path, data: &[u8]) -> Result<(), String> {
    let parent = target.parent().ok_or_else(|| "path has no parent directory".to_string())?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let tmp = parent.join(format!(".{name}.rendrix-tmp-{}-{nanos}", std::process::id()));
    let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|e| e.to_string())?;
    let write_res = f.write_all(data).and_then(|_| f.sync_all());
    drop(f);
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    if let Err(e) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

fn snapshot_tree(root: &Path, recursive: bool, out: &mut BTreeMap<String, (u64, u128, bool)>) {
    let Ok(meta) = fs::symlink_metadata(root) else { return };
    if !meta.is_dir() {
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
        out.insert(root.to_string_lossy().into_owned(), (meta.len(), mtime, false));
        return;
    }
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(m) = fs::symlink_metadata(&p) else { continue };
        let mtime = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
        let is_dir = m.is_dir();
        out.insert(p.to_string_lossy().into_owned(), (m.len(), mtime, is_dir));
        if recursive && is_dir && !m.file_type().is_symlink() {
            snapshot_tree(&p, true, out);
        }
    }
}

fn compute_checksum(path: &Path, alg: &str, cancel: Option<&AtomicBool>) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut buf = [0u8; 65_536];
    let to_hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    match alg.trim().to_ascii_lowercase().as_str() {
        "crc32" => {
            let mut h = crc32fast::Hasher::new();
            loop {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return Err("AbortError: checksum cancelled".into());
                }
                let n = file.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 { break; }
                h.update(&buf[..n]);
            }
            Ok(format!("{:08x}", h.finalize()))
        }
        "sha-1" | "sha1" => {
            let mut h = sha1::Sha1::new();
            loop {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) { return Err("AbortError: checksum cancelled".into()); }
                let n = file.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 { break; }
                h.update(&buf[..n]);
            }
            Ok(to_hex(&h.finalize()))
        }
        "sha-256" | "sha256" => {
            let mut h = sha2::Sha256::new();
            loop {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) { return Err("AbortError: checksum cancelled".into()); }
                let n = file.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 { break; }
                h.update(&buf[..n]);
            }
            Ok(to_hex(&h.finalize()))
        }
        "sha-384" | "sha384" => {
            let mut h = sha2::Sha384::new();
            loop {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) { return Err("AbortError: checksum cancelled".into()); }
                let n = file.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 { break; }
                h.update(&buf[..n]);
            }
            Ok(to_hex(&h.finalize()))
        }
        "sha-512" | "sha512" => {
            let mut h = sha2::Sha512::new();
            loop {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) { return Err("AbortError: checksum cancelled".into()); }
                let n = file.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 { break; }
                h.update(&buf[..n]);
            }
            Ok(to_hex(&h.finalize()))
        }
        other => Err(format!("NotSupportedError: checksum algorithm '{other}' is not supported")),
    }
}

fn dir_size_inner(dir: &Path, cancel: Option<&AtomicBool>, seen: &mut HashSet<PathBuf>) -> Result<(u64, u64), String> {
    let mut bytes = 0u64;
    let mut files = 0u64;
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err("AbortError: directory size calculation cancelled".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let p = entry.path();
        let meta = fs::symlink_metadata(&p).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if seen.insert(p.clone()) {
                let (b, f) = dir_size_inner(&p, cancel, seen)?;
                bytes += b;
                files += f;
            }
        } else {
            bytes += meta.len();
            files += 1;
        }
    }
    Ok((bytes, files))
}

fn walk_dir_inner(base: &Path, dir: &Path, max_depth: usize, depth: usize, out: &mut Vec<Value>) -> Result<(), String> {
    if depth > max_depth {
        return Ok(());
    }
    let mut entries: Vec<_> = fs::read_dir(dir).map_err(|e| e.to_string())?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let p = entry.path();
        let meta = match fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let rel = p.strip_prefix(base).unwrap_or(&p).to_string_lossy().replace('\\', "/");
        out.push(json!({
            "path": rel,
            "isFile": meta.is_file(),
            "isDirectory": meta.is_dir(),
            "isSymlink": meta.file_type().is_symlink(),
            "size": meta.len(),
        }));
        if meta.is_dir() && !meta.file_type().is_symlink() && depth < max_depth {
            walk_dir_inner(base, &p, max_depth, depth + 1, out)?;
        }
    }
    Ok(())
}

// ---- ZIP (deflate/store, Zip-Slip safe) -----------------------------------------------------

fn collect_archive_files(src: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let meta = fs::symlink_metadata(src).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_file() {
        let rel = src.strip_prefix(base).unwrap_or(src.file_name().map(Path::new).unwrap_or(src));
        let name = rel.to_string_lossy().replace('\\', "/");
        out.push((name, src.to_path_buf()));
    } else if meta.is_dir() {
        let mut entries: Vec<_> = fs::read_dir(src).map_err(|e| e.to_string())?.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            collect_archive_files(&e.path(), base, out)?;
            if out.len() > MAX_ARCHIVE_ENTRIES {
                return Err(format!("archive exceeds max entry count ({MAX_ARCHIVE_ENTRIES})"));
            }
        }
    }
    Ok(())
}

fn zip_create(src: &Path, out_path: &Path) -> Result<usize, String> {
    let base = if src.is_dir() { src } else { src.parent().unwrap_or(Path::new(".")) };
    let mut files = Vec::new();
    collect_archive_files(src, base, &mut files)?;
    let mut out = File::create(out_path).map_err(|e| e.to_string())?;
    let mut centrals: Vec<Vec<u8>> = Vec::with_capacity(files.len());
    let mut offset: u32 = 0;

    for (name, path) in &files {
        let data = fs::read(path).map_err(|e| e.to_string())?;
        let crc = crc32fast::hash(&data);
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&data).map_err(|e| e.to_string())?;
        let comp = enc.finish().map_err(|e| e.to_string())?;
        let (method, body) = if comp.len() < data.len() { (8u16, comp) } else { (0u16, data.clone()) };
        let name_b = name.as_bytes();

        let mut lh = Vec::with_capacity(30 + name_b.len());
        lh.extend_from_slice(&0x04034b50u32.to_le_bytes());
        lh.extend_from_slice(&20u16.to_le_bytes());
        lh.extend_from_slice(&0x0800u16.to_le_bytes());
        lh.extend_from_slice(&method.to_le_bytes());
        lh.extend_from_slice(&0u16.to_le_bytes());
        lh.extend_from_slice(&0x0021u16.to_le_bytes());
        lh.extend_from_slice(&crc.to_le_bytes());
        lh.extend_from_slice(&(body.len() as u32).to_le_bytes());
        lh.extend_from_slice(&(data.len() as u32).to_le_bytes());
        lh.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        lh.extend_from_slice(&0u16.to_le_bytes());
        lh.extend_from_slice(name_b);
        out.write_all(&lh).map_err(|e| e.to_string())?;
        out.write_all(&body).map_err(|e| e.to_string())?;

        let mut ch = Vec::with_capacity(46 + name_b.len());
        ch.extend_from_slice(&0x02014b50u32.to_le_bytes());
        ch.extend_from_slice(&0x0314u16.to_le_bytes());
        ch.extend_from_slice(&20u16.to_le_bytes());
        ch.extend_from_slice(&0x0800u16.to_le_bytes());
        ch.extend_from_slice(&method.to_le_bytes());
        ch.extend_from_slice(&0u16.to_le_bytes());
        ch.extend_from_slice(&0x0021u16.to_le_bytes());
        ch.extend_from_slice(&crc.to_le_bytes());
        ch.extend_from_slice(&(body.len() as u32).to_le_bytes());
        ch.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ch.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        ch.extend_from_slice(&0u16.to_le_bytes());
        ch.extend_from_slice(&0u16.to_le_bytes());
        ch.extend_from_slice(&0u16.to_le_bytes());
        ch.extend_from_slice(&0u16.to_le_bytes());
        ch.extend_from_slice(&(0o100644u32 << 16).to_le_bytes());
        ch.extend_from_slice(&offset.to_le_bytes());
        ch.extend_from_slice(name_b);
        centrals.push(ch);
        offset = offset.checked_add((lh.len() + body.len()) as u32).ok_or("ZIP exceeds 4 GiB")?;
    }

    let cd_start = offset;
    let mut cd_size: u32 = 0;
    for ch in &centrals {
        out.write_all(ch).map_err(|e| e.to_string())?;
        cd_size += ch.len() as u32;
    }
    out.write_all(&0x06054b50u32.to_le_bytes()).map_err(|e| e.to_string())?;
    out.write_all(&0u16.to_le_bytes()).map_err(|e| e.to_string())?;
    out.write_all(&0u16.to_le_bytes()).map_err(|e| e.to_string())?;
    out.write_all(&(files.len() as u16).to_le_bytes()).map_err(|e| e.to_string())?;
    out.write_all(&(files.len() as u16).to_le_bytes()).map_err(|e| e.to_string())?;
    out.write_all(&cd_size.to_le_bytes()).map_err(|e| e.to_string())?;
    out.write_all(&cd_start.to_le_bytes()).map_err(|e| e.to_string())?;
    out.write_all(&0u16.to_le_bytes()).map_err(|e| e.to_string())?;
    Ok(files.len())
}

fn read_u16(b: &[u8], off: usize) -> Result<u16, String> {
    let s = b.get(off..off + 2).ok_or("truncated ZIP header")?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32(b: &[u8], off: usize) -> Result<u32, String> {
    let s = b.get(off..off + 4).ok_or("truncated ZIP header")?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn zip_list_or_extract(zip_path: &Path, dest: Option<&Path>) -> Result<Vec<Value>, String> {
    let bytes = fs::read(zip_path).map_err(|e| e.to_string())?;
    if bytes.len() < 22 {
        return Err("invalid ZIP file (too short)".into());
    }
    let search_start = bytes.len().saturating_sub(65_557);
    let eocd = (search_start..=bytes.len() - 22)
        .rev()
        .find(|&i| bytes[i..i + 4] == 0x06054b50u32.to_le_bytes())
        .ok_or("invalid ZIP file: EOCD not found")?;
    let total_entries = read_u16(&bytes, eocd + 10)? as usize;
    if total_entries > MAX_ARCHIVE_ENTRIES {
        return Err(format!("ZIP exceeds max entry count ({MAX_ARCHIVE_ENTRIES})"));
    }
    let cd_offset = read_u32(&bytes, eocd + 16)? as usize;
    let mut pos = cd_offset;
    let mut entries = Vec::with_capacity(total_entries);
    let mut total_uncompressed = 0u64;

    if let Some(d) = dest {
        fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }

    for _ in 0..total_entries {
        if read_u32(&bytes, pos)? != 0x02014b50 {
            return Err("corrupt ZIP central directory entry".into());
        }
        let method = read_u16(&bytes, pos + 10)?;
        let crc = read_u32(&bytes, pos + 16)?;
        let comp_size = read_u32(&bytes, pos + 20)? as usize;
        let uncomp_size = read_u32(&bytes, pos + 24)? as u64;
        let name_len = read_u16(&bytes, pos + 28)? as usize;
        let extra_len = read_u16(&bytes, pos + 30)? as usize;
        let comment_len = read_u16(&bytes, pos + 32)? as usize;
        let local_off = read_u32(&bytes, pos + 42)? as usize;
        let name_end = pos + 46 + name_len;
        let name = String::from_utf8(bytes.get(pos + 46..name_end).ok_or("truncated ZIP name")?.to_vec())
            .map_err(|_| "ZIP entry name is not valid UTF-8")?;
        pos = name_end + extra_len + comment_len;

        total_uncompressed = total_uncompressed.saturating_add(uncomp_size);
        if total_uncompressed > MAX_ARCHIVE_BYTES {
            return Err(format!("ZIP exceeds max uncompressed limit ({MAX_ARCHIVE_BYTES} bytes)"));
        }

        if let Some(d) = dest {
            if name.ends_with('/') {
                let target = safe_archive_entry_path(d, name.trim_end_matches('/'))?;
                fs::create_dir_all(target).map_err(|e| e.to_string())?;
            } else {
                let target = safe_archive_entry_path(d, &name)?;
                if read_u32(&bytes, local_off)? != 0x04034b50 {
                    return Err("corrupt ZIP local file header".into());
                }
                let lh_name = read_u16(&bytes, local_off + 26)? as usize;
                let lh_extra = read_u16(&bytes, local_off + 28)? as usize;
                let data_start = local_off + 30 + lh_name + lh_extra;
                let raw = bytes.get(data_start..data_start + comp_size).ok_or("truncated ZIP data")?;
                let mut decoded = Vec::new();
                match method {
                    0 => decoded.extend_from_slice(raw),
                    8 => {
                        DeflateDecoder::new(raw)
                            .take(MAX_ARCHIVE_BYTES + 1)
                            .read_to_end(&mut decoded)
                            .map_err(|e| format!("ZIP inflate failed: {e}"))?;
                    }
                    other => return Err(format!("unsupported ZIP compression method {other}")),
                }
                if decoded.len() as u64 > MAX_ARCHIVE_BYTES {
                    return Err("ZIP entry exceeds size limit".into());
                }
                if crc32fast::hash(&decoded) != crc {
                    return Err(format!("ZIP CRC-32 mismatch for '{name}'"));
                }
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                write_atomic(&target, &decoded)?;
            }
        }
        entries.push(json!({ "name": name, "size": uncomp_size, "compressedSize": comp_size, "method": method }));
    }
    Ok(entries)
}

// ---- TAR (ustar, optional gzip) -------------------------------------------------------------

fn write_tar_octal(buf: &mut [u8], value: u64) {
    let s = format!("{value:0width$o}\0", width = buf.len() - 1);
    buf.copy_from_slice(s.as_bytes());
}

fn tar_header(name: &str, size: u64, mode: u32, kind: u8) -> Result<[u8; 512], String> {
    let mut h = [0u8; 512];
    let bytes = name.as_bytes();
    if bytes.len() <= 100 {
        h[..bytes.len()].copy_from_slice(bytes);
    } else {
        let split = name.rfind('/').ok_or_else(|| format!("TAR entry name too long: '{name}'"))?;
        let (prefix, leaf) = (&name[..split], &name[split + 1..]);
        if prefix.len() > 155 || leaf.len() > 100 {
            return Err(format!("TAR entry name exceeds ustar limits: '{name}'"));
        }
        h[..leaf.len()].copy_from_slice(leaf.as_bytes());
        h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    }
    write_tar_octal(&mut h[100..108], mode as u64);
    write_tar_octal(&mut h[108..116], 0);
    write_tar_octal(&mut h[116..124], 0);
    write_tar_octal(&mut h[124..136], size);
    write_tar_octal(&mut h[136..148], 0);
    h[148..156].fill(b' ');
    h[156] = kind;
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    let sum: u32 = h.iter().map(|&b| b as u32).sum();
    let chk = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(chk.as_bytes());
    Ok(h)
}

fn tar_create(src: &Path, out_path: &Path, gzip: bool) -> Result<usize, String> {
    let base = if src.is_dir() { src } else { src.parent().unwrap_or(Path::new(".")) };
    let mut files = Vec::new();
    collect_archive_files(src, base, &mut files)?;
    let mut raw = Vec::new();
    for (name, path) in &files {
        let data = fs::read(path).map_err(|e| e.to_string())?;
        let header = tar_header(name, data.len() as u64, 0o644, b'0')?;
        raw.extend_from_slice(&header);
        raw.extend_from_slice(&data);
        let pad = (512 - (data.len() % 512)) % 512;
        if pad > 0 {
            raw.resize(raw.len() + pad, 0);
        }
    }
    raw.resize(raw.len() + 1024, 0);
    let final_bytes = if gzip {
        let mut out = Vec::new();
        GzEncoder::new(raw.as_slice(), Compression::default()).read_to_end(&mut out).map_err(|e| e.to_string())?;
        out
    } else {
        raw
    };
    write_atomic(out_path, &final_bytes)?;
    Ok(files.len())
}

fn parse_tar_str(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).trim().to_string()
}

fn parse_tar_octal(field: &[u8]) -> Result<u64, String> {
    let s = parse_tar_str(field);
    if s.is_empty() { return Ok(0); }
    u64::from_str_radix(&s, 8).map_err(|_| format!("invalid TAR octal '{s}'"))
}

fn tar_list_or_extract(tar_path: &Path, dest: Option<&Path>, gzip: bool) -> Result<Vec<Value>, String> {
    let file_bytes = fs::read(tar_path).map_err(|e| e.to_string())?;
    let bytes = if gzip {
        let mut dec = Vec::new();
        GzDecoder::new(file_bytes.as_slice()).take(MAX_ARCHIVE_BYTES + 1).read_to_end(&mut dec).map_err(|e| e.to_string())?;
        if dec.len() as u64 > MAX_ARCHIVE_BYTES {
            return Err("TAR.GZ exceeds maximum uncompressed size".into());
        }
        dec
    } else {
        file_bytes
    };
    if let Some(d) = dest {
        fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let mut pos = 0usize;
    let mut total = 0u64;
    let mut entries = Vec::new();
    while pos + 512 <= bytes.len() {
        let h = &bytes[pos..pos + 512];
        pos += 512;
        if h.iter().all(|&b| b == 0) {
            break;
        }
        let name_part = parse_tar_str(&h[0..100]);
        let prefix = parse_tar_str(&h[345..500]);
        let name = if prefix.is_empty() { name_part } else { format!("{prefix}/{name_part}") };
        let size = parse_tar_octal(&h[124..136])?;
        let kind = h[156];
        let padded = ((size + 511) / 512) * 512;
        let data_end = pos.checked_add(size as usize).ok_or("TAR overflow")?;
        if data_end > bytes.len() {
            return Err("truncated TAR entry".into());
        }
        total = total.saturating_add(size);
        if total > MAX_ARCHIVE_BYTES || entries.len() >= MAX_ARCHIVE_ENTRIES {
            return Err("TAR archive exceeds safety limits".into());
        }
        if kind == b'1' || kind == b'2' {
            return Err(format!("TAR archive contains disallowed link entry '{name}'"));
        }
        if let Some(d) = dest {
            if kind == b'5' {
                let target = safe_archive_entry_path(d, name.trim_end_matches('/'))?;
                fs::create_dir_all(target).map_err(|e| e.to_string())?;
            } else if kind == b'0' || kind == 0 {
                let target = safe_archive_entry_path(d, &name)?;
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                write_atomic(&target, &bytes[pos..data_end])?;
            }
        }
        entries.push(json!({ "name": name, "size": size, "type": if kind == b'5' { "dir" } else { "file" } }));
        pos = pos.saturating_add(padded as usize);
    }
    Ok(entries)
}

// ---- Trash / Recycle Bin --------------------------------------------------------------------

fn percent_encode_path(p: &Path) -> String {
    let mut out = String::new();
    for &b in p.to_string_lossy().as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn move_to_trash(path: &Path) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .ok_or("cannot locate FreeDesktop Trash directory")?
            .join("Trash");
        let files_dir = base.join("files");
        let info_dir = base.join("info");
        fs::create_dir_all(&files_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&info_dir).map_err(|e| e.to_string())?;
        let leaf = path.file_name().ok_or("path has no file name")?.to_string_lossy().into_owned();
        let mut dest_name = leaf.clone();
        let mut n = 1u32;
        while files_dir.join(&dest_name).exists() || info_dir.join(format!("{dest_name}.trashinfo")).exists() {
            dest_name = format!("{leaf}.{n}");
            n += 1;
        }
        let dest_file = files_dir.join(&dest_name);
        let info_file = info_dir.join(format!("{dest_name}.trashinfo"));
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let info = format!("[Trash Info]\nPath={}\nDeletionDate={}\n", percent_encode_path(path), format_unix_iso(secs));
        fs::write(&info_file, info).map_err(|e| e.to_string())?;
        if fs::rename(path, &dest_file).is_err() {
            if path.is_dir() {
                copy_dir_all(path, &dest_file)?;
                fs::remove_dir_all(path).map_err(|e| e.to_string())?;
            } else {
                fs::copy(path, &dest_file).map_err(|e| e.to_string())?;
                fs::remove_file(path).map_err(|e| e.to_string())?;
            }
        }
        return Ok(dest_file.to_string_lossy().into_owned());
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").ok_or("cannot locate macOS HOME directory")?;
        let trash = PathBuf::from(home).join(".Trash");
        fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
        let leaf = path.file_name().ok_or("path has no file name")?.to_string_lossy().into_owned();
        let mut dest = trash.join(&leaf);
        let mut n = 1u32;
        while dest.exists() {
            dest = trash.join(format!("{leaf}.{n}"));
            n += 1;
        }
        fs::rename(path, &dest).map_err(|e| e.to_string())?;
        return Ok(dest.to_string_lossy().into_owned());
    }
    #[cfg(windows)]
    {
        let _ = path;
        return Err("NotSupportedError: native Windows Recycle Bin integration is not implemented in this build".into());
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = path;
        Err("NotSupportedError: trash is not supported on this platform".into())
    }
}

#[cfg(target_os = "linux")]
fn copy_dir_all(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let p = entry.path();
        let meta = fs::symlink_metadata(&p).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() { continue; }
        let target = dst.join(entry.file_name());
        if meta.is_dir() {
            copy_dir_all(&p, &target)?;
        } else {
            fs::copy(&p, &target).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn format_unix_iso(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let h = tod / 3600;
    let m = (tod % 3600) / 60;
    let s = tod % 60;
    // Howard Hinnant civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = mp + if mp < 10 { 3 } else { -9 };
    let yr = y + if mo <= 2 { 1 } else { 0 };
    format!("{yr:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}")
}

/// Dispatch extended `fs_*` host operations (the 4 original ops stay in `host.rs`).
pub(crate) fn fs_ext_op(
    state: &mut FsState,
    perms: &Permissions,
    lifetime: &Lifetime,
    op: &str,
    args: &[Val],
) -> Option<Result<Val, String>> {
    Some(match op {
        "fs_read_bytes" => require_read(perms, s(args, 0)).and_then(|p| {
            let bytes = fs::read(p).map_err(|e| e.to_string())?;
            Ok(Val::Str(base64_encode(&bytes)))
        }),
        "fs_write_bytes" => require_write(perms, s(args, 0)).and_then(|p| {
            let data = base64_decode(s(args, 1)).ok_or("EncodingError: invalid base64 payload")?;
            fs::write(p, data).map_err(|e| e.to_string())?;
            Ok(Val::Undefined)
        }),
        "fs_write_atomic" => require_write(perms, s(args, 0)).and_then(|p| {
            let data = base64_decode(s(args, 1)).ok_or("EncodingError: invalid base64 payload")?;
            write_atomic(&p, &data)?;
            Ok(Val::Undefined)
        }),
        "fs_append_bytes" => require_write(perms, s(args, 0)).and_then(|p| {
            let data = base64_decode(s(args, 1)).ok_or("EncodingError: invalid base64 payload")?;
            let mut f = OpenOptions::new().create(true).append(true).open(p).map_err(|e| e.to_string())?;
            f.write_all(&data).map_err(|e| e.to_string())?;
            Ok(Val::Undefined)
        }),
        "fs_stat" => require_read(perms, s(args, 0)).and_then(|p| {
            let m = fs::metadata(p).map_err(|e| e.to_string())?;
            Ok(Val::Str(meta_json(&m).to_string()))
        }),
        "fs_lstat" => {
            let raw = s(args, 0);
            let pb = PathBuf::from(raw);
            let parent = pb.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
            let ok = fs::canonicalize(parent)
                .ok()
                .is_some_and(|cp| perms.fs_read.iter().any(|r| fs::canonicalize(r).map(|cr| cp.starts_with(cr)).unwrap_or(false)));
            if !ok {
                return Some(Err("filesystem read is not permitted for this path".into()));
            }
            fs::symlink_metadata(&pb).map(|m| Val::Str(meta_json(&m).to_string())).map_err(|e| e.to_string())
        }
        "fs_mkdir" => require_write(perms, s(args, 0)).and_then(|p| {
            if bool_arg(args, 1) { fs::create_dir_all(p) } else { fs::create_dir(p) }.map_err(|e| e.to_string())?;
            Ok(Val::Undefined)
        }),
        "fs_remove" => require_write(perms, s(args, 0)).and_then(|p| {
            let recursive = bool_arg(args, 1);
            let m = fs::symlink_metadata(&p).map_err(|e| e.to_string())?;
            if m.is_dir() && !m.file_type().is_symlink() {
                if recursive { fs::remove_dir_all(p) } else { fs::remove_dir(p) }.map_err(|e| e.to_string())?;
            } else {
                fs::remove_file(p).map_err(|e| e.to_string())?;
            }
            Ok(Val::Undefined)
        }),
        "fs_rename" => (|| {
            let from = require_write(perms, s(args, 0))?;
            let to = require_write(perms, s(args, 1))?;
            fs::rename(from, to).map_err(|e| e.to_string())?;
            Ok(Val::Undefined)
        })(),
        "fs_copy_file" => (|| {
            let from = require_read(perms, s(args, 0))?;
            let to = require_write(perms, s(args, 1))?;
            let n = fs::copy(from, to).map_err(|e| e.to_string())?;
            Ok(Val::Num(n as f64))
        })(),
        "fs_chmod" => require_write(perms, s(args, 0)).and_then(|p| {
            let mode = num(args, 1) as u32;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&p, fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())?;
            }
            #[cfg(not(unix))]
            {
                let mut perm = fs::metadata(&p).map_err(|e| e.to_string())?.permissions();
                perm.set_readonly(mode & 0o222 == 0);
                fs::set_permissions(&p, perm).map_err(|e| e.to_string())?;
            }
            Ok(Val::Undefined)
        }),
        "fs_mkdtemp" => (|| {
            let base = if s(args, 0).is_empty() {
                let first = perms.fs_write.first().ok_or("filesystem write is not permitted (no allowed directory)")?;
                first.clone()
            } else {
                require_write(perms, s(args, 0))?
            };
            let prefix = s(args, 1);
            let safe_prefix: String = prefix.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let dir = base.join(format!("{}{}-{nanos}", if safe_prefix.is_empty() { "rendrix-" } else { &safe_prefix }, std::process::id()));
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            state.temp_paths.push(dir.clone());
            Ok(Val::Str(dir.to_string_lossy().into_owned()))
        })(),
        "fs_create_temp_file" => (|| {
            let base = if s(args, 0).is_empty() {
                perms.fs_write.first().ok_or("filesystem write is not permitted")?.clone()
            } else {
                require_write(perms, s(args, 0))?
            };
            let prefix: String = s(args, 1).chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
            let ext: String = s(args, 2).chars().filter(|c| c.is_ascii_alphanumeric() || *c == '.').collect();
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let file_path = base.join(format!("{}{}-{nanos}{ext}", if prefix.is_empty() { "rendrix-" } else { &prefix }, std::process::id()));
            OpenOptions::new().write(true).create_new(true).open(&file_path).map_err(|e| e.to_string())?;
            state.temp_paths.push(file_path.clone());
            Ok(Val::Str(file_path.to_string_lossy().into_owned()))
        })(),
        "fs_cleanup_temp" => Ok(Val::Num(state.cleanup_temp() as f64)),
        // ---- Advisory file locking ----
        "fs_lock" => (|| {
            let exclusive = bool_arg(args, 1);
            let path = if exclusive { require_write(perms, s(args, 0))? } else { require_read(perms, s(args, 0))? };
            let file = if exclusive {
                OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path).map_err(|e| e.to_string())?
            } else {
                File::open(path).map_err(|e| e.to_string())?
            };
            let res = if exclusive { file.try_lock() } else { file.try_lock_shared() };
            res.map_err(|e| format!("LockError: {e}"))?;
            let id = state.alloc_id();
            state.locks.insert(id, file);
            Ok(Val::Num(id as f64))
        })(),
        "fs_unlock" => {
            let id = num(args, 0) as u32;
            if let Some(f) = state.locks.remove(&id) {
                let _ = f.unlock();
                Ok(Val::Bool(true))
            } else {
                Ok(Val::Bool(false))
            }
        }
        // ---- Memory-mapped files (read-only) ----
        "fs_mmap_open" => require_read(perms, s(args, 0)).and_then(|p| {
            let file = File::open(&p).map_err(|e| e.to_string())?;
            // Safety: read-only mapping owned by this session's FsState; documented advisory caveat.
            let map = unsafe { Mmap::map(&file) }.map_err(|e| e.to_string())?;
            let len = map.len();
            let id = state.alloc_id();
            state.mmaps.insert(id, (map, p));
            Ok(Val::Str(json!({ "id": id, "size": len }).to_string()))
        }),
        "fs_mmap_read" => {
            let id = num(args, 0) as u32;
            let offset = num(args, 1).max(0.0) as usize;
            let len = (num(args, 2).max(0.0) as usize).min(MAX_CHUNK_BYTES);
            let Some((map, _)) = state.mmaps.get(&id) else {
                return Some(Err("InvalidHandleError: unknown mmap handle".into()));
            };
            let start = offset.min(map.len());
            let end = start.saturating_add(len).min(map.len());
            Ok(Val::Str(base64_encode(&map[start..end])))
        }
        "fs_mmap_close" => Ok(Val::Bool(state.mmaps.remove(&(num(args, 0) as u32)).is_some())),
        // ---- Streaming file handles ----
        "fs_open" => (|| {
            let mode = match s(args, 1) {
                "w" | "write" => OpenMode::Write,
                "a" | "append" => OpenMode::Append,
                _ => OpenMode::Read,
            };
            let (p, file) = match mode {
                OpenMode::Read => {
                    let p = require_read(perms, s(args, 0))?;
                    let f = File::open(&p).map_err(|e| e.to_string())?;
                    (p, f)
                }
                OpenMode::Write => {
                    let p = require_write(perms, s(args, 0))?;
                    let f = OpenOptions::new().write(true).create(true).truncate(true).open(&p).map_err(|e| e.to_string())?;
                    (p, f)
                }
                OpenMode::Append => {
                    let p = require_write(perms, s(args, 0))?;
                    let f = OpenOptions::new().write(true).create(true).append(true).open(&p).map_err(|e| e.to_string())?;
                    (p, f)
                }
            };
            let _ = p;
            let id = state.alloc_id();
            state.handles.insert(id, FileHandle { file, _mode: mode });
            Ok(Val::Num(id as f64))
        })(),
        "fs_read_chunk" => {
            let id = num(args, 0) as u32;
            let len = (num(args, 1).max(1.0) as usize).min(MAX_CHUNK_BYTES);
            let Some(h) = state.handles.get_mut(&id) else {
                return Some(Err("InvalidHandleError: unknown file handle".into()));
            };
            if let Some(Val::Num(off)) = args.get(2) {
                if let Err(e) = h.file.seek(SeekFrom::Start((*off).max(0.0) as u64)) {
                    return Some(Err(e.to_string()));
                }
            }
            let mut buf = vec![0u8; len];
            match h.file.read(&mut buf) {
                Ok(n) => {
                    buf.truncate(n);
                    Ok(Val::Str(json!({ "bytesRead": n, "data": base64_encode(&buf), "eof": n == 0 }).to_string()))
                }
                Err(e) => Err(e.to_string()),
            }
        }
        "fs_write_chunk" => {
            let id = num(args, 0) as u32;
            let data = match base64_decode(s(args, 1)) {
                Some(d) => d,
                None => return Some(Err("EncodingError: invalid base64 payload".into())),
            };
            let Some(h) = state.handles.get_mut(&id) else {
                return Some(Err("InvalidHandleError: unknown file handle".into()));
            };
            match h.file.write_all(&data) {
                Ok(()) => Ok(Val::Num(data.len() as f64)),
                Err(e) => Err(e.to_string()),
            }
        }
        "fs_close_handle" => Ok(Val::Bool(state.handles.remove(&(num(args, 0) as u32)).is_some())),
        // ---- Native watching (cross-platform polling snapshot diff) ----
        "fs_watch" => (|| {
            if state.watchers.len() >= MAX_WATCHERS {
                return Err(format!("QuotaExceededError: max {MAX_WATCHERS} watchers per session"));
            }
            let path = require_read(perms, s(args, 0))?;
            let recursive = bool_arg(args, 1);
            let interval_ms = num(args, 2).clamp(50.0, 10_000.0) as u64;
            let id = state.alloc_id();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = stop.clone();
            let token = lifetime.token();
            let tx = state.event_tx.clone();
            let mut prev = BTreeMap::new();
            snapshot_tree(&path, recursive, &mut prev);
            thread::spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) && !token.cancelled() {
                    thread::sleep(Duration::from_millis(interval_ms));
                    if stop_bg.load(Ordering::Relaxed) || token.cancelled() { break; }
                    let mut next = BTreeMap::new();
                    snapshot_tree(&path, recursive, &mut next);
                    for (k, v) in &next {
                        match prev.get(k) {
                            None => { let _ = tx.send(json!({ "id": id, "event": "create", "path": k })); }
                            Some(old) if old != v => { let _ = tx.send(json!({ "id": id, "event": "modify", "path": k })); }
                            _ => {}
                        }
                    }
                    for k in prev.keys() {
                        if !next.contains_key(k) {
                            let _ = tx.send(json!({ "id": id, "event": "remove", "path": k }));
                        }
                    }
                    prev = next;
                }
            });
            state.watchers.insert(id, WatcherHandle { stop });
            Ok(Val::Num(id as f64))
        })(),
        "fs_unwatch" => Ok(Val::Bool(state.watchers.remove(&(num(args, 0) as u32)).is_some())),
        "fs_poll_events" => {
            let events = state.drain_events();
            Ok(Val::Str(Value::Array(events).to_string()))
        }
        // ---- Checksums, dirSize, recursive walk, cancel ----
        "fs_checksum" => require_read(perms, s(args, 0)).and_then(|p| {
            let alg = if s(args, 1).is_empty() { "sha-256" } else { s(args, 1) };
            Ok(Val::Str(compute_checksum(&p, alg, None)?))
        }),
        "fs_dir_size" => require_read(perms, s(args, 0)).and_then(|p| {
            let mut seen = HashSet::new();
            let (bytes, files) = dir_size_inner(&p, None, &mut seen)?;
            Ok(Val::Str(json!({ "bytes": bytes, "files": files }).to_string()))
        }),
        "fs_walk_dir" => require_read(perms, s(args, 0)).and_then(|p| {
            let max_depth = (args.get(1).and_then(|v| v.as_f64()).unwrap_or(16.0) as usize).min(64);
            let mut out = Vec::new();
            walk_dir_inner(&p, &p, max_depth, 0, &mut out)?;
            Ok(Val::Str(Value::Array(out).to_string()))
        }),
        "fs_cancel" => {
            let id = num(args, 0) as u32;
            if let Some(flag) = state.cancels.get(&id) {
                flag.store(true, Ordering::Relaxed);
                Ok(Val::Bool(true))
            } else {
                Ok(Val::Bool(false))
            }
        }
        // ---- Trash / Recycle bin ----
        "fs_trash" => require_write(perms, s(args, 0)).and_then(|p| Ok(Val::Str(move_to_trash(&p)?))),
        // ---- Archives (GZIP / ZIP / TAR) ----
        "fs_gzip" => (|| {
            let src = require_read(perms, s(args, 0))?;
            let dst = require_write(perms, s(args, 1))?;
            let bytes = fs::read(src).map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            GzEncoder::new(bytes.as_slice(), Compression::default()).read_to_end(&mut out).map_err(|e| e.to_string())?;
            write_atomic(&dst, &out)?;
            Ok(Val::Num(out.len() as f64))
        })(),
        "fs_gunzip" => (|| {
            let src = require_read(perms, s(args, 0))?;
            let dst = require_write(perms, s(args, 1))?;
            let bytes = fs::read(src).map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            GzDecoder::new(bytes.as_slice()).take(MAX_ARCHIVE_BYTES + 1).read_to_end(&mut out).map_err(|e| e.to_string())?;
            if out.len() as u64 > MAX_ARCHIVE_BYTES {
                return Err("decompressed file exceeds safety limit".into());
            }
            write_atomic(&dst, &out)?;
            Ok(Val::Num(out.len() as f64))
        })(),
        "fs_zip_create" => (|| {
            let src = require_read(perms, s(args, 0))?;
            let dst = require_write(perms, s(args, 1))?;
            Ok(Val::Num(zip_create(&src, &dst)? as f64))
        })(),
        "fs_zip_list" => require_read(perms, s(args, 0)).and_then(|p| {
            Ok(Val::Str(Value::Array(zip_list_or_extract(&p, None)?).to_string()))
        }),
        "fs_zip_extract" => (|| {
            let src = require_read(perms, s(args, 0))?;
            let dst = require_write(perms, s(args, 1))?;
            Ok(Val::Str(Value::Array(zip_list_or_extract(&src, Some(&dst))?).to_string()))
        })(),
        "fs_tar_create" => (|| {
            let src = require_read(perms, s(args, 0))?;
            let dst = require_write(perms, s(args, 1))?;
            let gzip = bool_arg(args, 2);
            Ok(Val::Num(tar_create(&src, &dst, gzip)? as f64))
        })(),
        "fs_tar_list" => require_read(perms, s(args, 0)).and_then(|p| {
            Ok(Val::Str(Value::Array(tar_list_or_extract(&p, None, bool_arg(args, 1))?).to_string()))
        }),
        "fs_tar_extract" => (|| {
            let src = require_read(perms, s(args, 0))?;
            let dst = require_write(perms, s(args, 1))?;
            Ok(Val::Str(Value::Array(tar_list_or_extract(&src, Some(&dst), bool_arg(args, 2))?).to_string()))
        })(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rendrix-fsext-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn zip_and_tar_roundtrip_and_traversal_blocked() {
        let root = temp_root("arch");
        let src = root.join("src");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("hello.txt"), b"hello zip").unwrap();
        fs::write(src.join("nested/world.txt"), b"hello world").unwrap();

        let zip_file = root.join("out.zip");
        assert_eq!(zip_create(&src, &zip_file).unwrap(), 2);
        let dest = root.join("unzipped");
        zip_list_or_extract(&zip_file, Some(&dest)).unwrap();
        assert_eq!(fs::read(dest.join("hello.txt")).unwrap(), b"hello zip");
        assert_eq!(fs::read(dest.join("nested/world.txt")).unwrap(), b"hello world");

        let tar_gz = root.join("out.tar.gz");
        assert_eq!(tar_create(&src, &tar_gz, true).unwrap(), 2);
        let tdest = root.join("untarred");
        tar_list_or_extract(&tar_gz, Some(&tdest), true).unwrap();
        assert_eq!(fs::read(tdest.join("nested/world.txt")).unwrap(), b"hello world");

        assert!(safe_archive_entry_path(&dest, "../escape.txt").is_err());
        assert!(safe_archive_entry_path(&dest, "/etc/passwd").is_err());
        assert!(safe_archive_entry_path(&dest, "foo\\..\\bar").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn atomic_write_checksum_mmap_and_lock() {
        let root = temp_root("ops");
        let perms = Permissions { fs_read: vec![root.clone()], fs_write: vec![root.clone()], ..Default::default() };
        let life = Lifetime::default();
        let mut st = FsState::new();
        let file = root.join("data.bin");
        let fstr = file.to_string_lossy().into_owned();
        let payload = b"atomic-rendrix-payload";
        fs_ext_op(&mut st, &perms, &life, "fs_write_atomic", &[Val::Str(fstr.clone()), Val::Str(base64_encode(payload))]).unwrap().unwrap();
        let sum = fs_ext_op(&mut st, &perms, &life, "fs_checksum", &[Val::Str(fstr.clone()), Val::Str("sha-256".into())]).unwrap().unwrap();
        assert_eq!(sum.as_str().unwrap().len(), 64);

        let mm: Value = serde_json::from_str(fs_ext_op(&mut st, &perms, &life, "fs_mmap_open", &[Val::Str(fstr.clone())]).unwrap().unwrap().as_str().unwrap()).unwrap();
        let mid = mm["id"].as_u64().unwrap() as f64;
        let slice = fs_ext_op(&mut st, &perms, &life, "fs_mmap_read", &[Val::Num(mid), Val::Num(7.0), Val::Num(7.0)]).unwrap().unwrap();
        assert_eq!(base64_decode(slice.as_str().unwrap()).unwrap(), b"rendrix");
        fs_ext_op(&mut st, &perms, &life, "fs_mmap_close", &[Val::Num(mid)]).unwrap().unwrap();

        let lid = fs_ext_op(&mut st, &perms, &life, "fs_lock", &[Val::Str(fstr), Val::Bool(true)]).unwrap().unwrap();
        assert_eq!(fs_ext_op(&mut st, &perms, &life, "fs_unlock", &[lid]).unwrap().unwrap(), Val::Bool(true));
        let _ = fs::remove_dir_all(&root);
    }
}
