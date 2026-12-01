use crate::bitmap::Frame;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const CACHE_MAGIC: &[u8; 8] = b"SIFT0001";

pub fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("Sift").join("cache"))
}

fn cache_key(path: &Path, max_dim: u32, frame_count: u8) -> io::Result<String> {
    let meta = fs::metadata(path)?;
    let size = meta.len();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    let norm_path = path.to_string_lossy().to_ascii_lowercase();
    let h1 = fnv1a_64(norm_path.as_bytes(), 0xcbf29ce484222325);
    let mut extra = [0u8; 29];
    extra[0..8].copy_from_slice(&size.to_le_bytes());
    extra[8..24].copy_from_slice(&mtime.to_le_bytes());
    extra[24..28].copy_from_slice(&max_dim.to_le_bytes());
    extra[28] = frame_count;
    let h2 = fnv1a_64(&extra, h1 ^ 0x9e3779b97f4a7c15);

    Ok(format!("{h1:016x}_{h2:016x}.sift"))
}

fn fnv1a_64(data: &[u8], mut hash: u64) -> u64 {
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub fn load_frames(path: &Path, max_dim: u32, frame_count: u8) -> Option<Vec<Frame>> {
    let dir = cache_dir()?;
    let key = cache_key(path, max_dim, frame_count).ok()?;
    let bytes = fs::read(dir.join(key)).ok()?;
    if bytes.len() < 12 || &bytes[0..8] != CACHE_MAGIC {
        return None;
    }

    let count = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
    if count == 0 || count > 16 {
        return None;
    }

    let mut pos = 12usize;
    let mut frames = Vec::with_capacity(count);
    for _ in 0..count {
        if pos + 12 > bytes.len() {
            return None;
        }
        let width = u32::from_le_bytes(bytes[pos..pos + 4].try_into().ok()?);
        let height = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().ok()?);
        let len = u32::from_le_bytes(bytes[pos + 8..pos + 12].try_into().ok()?) as usize;
        pos += 12;

        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if len != expected || pos + len > bytes.len() {
            return None;
        }
        frames.push(Frame {
            width,
            height,
            bgra: bytes[pos..pos + len].to_vec(),
        });
        pos += len;
    }

    Some(frames)
}

pub fn save_frames(path: &Path, max_dim: u32, frame_count: u8, frames: &[Frame]) -> io::Result<()> {
    let Some(dir) = cache_dir() else {
        return Ok(());
    };
    fs::create_dir_all(&dir)?;
    let key = cache_key(path, max_dim, frame_count)?;

    let total_bytes: usize = 12 + frames.iter().map(|f| 12 + f.bgra.len()).sum::<usize>();
    let mut buf = Vec::with_capacity(total_bytes);
    buf.extend_from_slice(CACHE_MAGIC);
    buf.extend_from_slice(&(frames.len() as u32).to_le_bytes());

    for frame in frames {
        buf.extend_from_slice(&frame.width.to_le_bytes());
        buf.extend_from_slice(&frame.height.to_le_bytes());
        buf.extend_from_slice(&(frame.bgra.len() as u32).to_le_bytes());
        buf.extend_from_slice(&frame.bgra);
    }

    let target = dir.join(&key);
    let tmp = dir.join(format!("{key}.tmp"));
    fs::write(&tmp, &buf)?;
    let _ = fs::rename(&tmp, &target);
    Ok(())
}

pub fn clear_cache() -> io::Result<usize> {
    let Some(dir) = cache_dir() else {
        return Ok(0);
    };
    if !dir.exists() {
        return Ok(0);
    }
    let mut removed = 0usize;
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        if entry.path().extension().and_then(|e| e.to_str()) == Some("sift") {
            if fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

pub fn cached_count() -> usize {
    let Some(dir) = cache_dir() else {
        return 0;
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("sift"))
        .count()
}
