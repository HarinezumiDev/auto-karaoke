use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Extract a project archive into `dest` with zip-bomb guards.
/// Returns the directory that holds the archive's top-level content
/// (strips a single common root folder if present).
/// `on_progress` is called after each written entry with (done, total).
pub fn extract_archive(
    state: &AppState,
    zip_path: &Path,
    dest: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
) -> ApiResult<PathBuf> {
    let file = std::fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| ApiError::BadRequest(format!("invalid zip archive: {e}")))?;

    let limits = &state.config.uploads;
    if archive.len() as u64 > limits.max_archive_files {
        return Err(ApiError::BadRequest(format!(
            "archive has too many entries (max {})",
            limits.max_archive_files
        )));
    }

    let mut total: u64 = 0;
    let max_extract = limits.max_extract_mb << 20;
    let mut written: Vec<PathBuf> = Vec::new();
    let total_entries = archive.len() as u64;
    let mut done_entries = 0u64;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)
            .map_err(|e| ApiError::BadRequest(format!("cannot read archive entry {i}: {e}")))?;
        let name = entry.name().to_string();
        if name.ends_with('/') || name.is_empty() {
            continue;
        }
        // Reject traversal / absolute paths / symlinks.
        let rel = Path::new(&name);
        if rel.is_absolute()
            || rel.components().any(|c| !matches!(c, Component::Normal(_)))
            || entry.is_dir()
            || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
        {
            return Err(ApiError::BadRequest(format!("unsafe path in archive: {name}")));
        }
        total += entry.size();
        if total > max_extract {
            return Err(ApiError::BadRequest(format!(
                "archive expands beyond {} MiB",
                limits.max_extract_mb
            )));
        }
        let out = dest.join(rel);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut buf = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut buf)?;
        if buf.len() as u64 != entry.size() {
            return Err(ApiError::BadRequest("archive entry size mismatch".into()));
        }
        std::fs::write(&out, &buf)?;
        written.push(rel.to_path_buf());
        done_entries += 1;
        on_progress(done_entries, total_entries);
    }

    // Strip a single common root folder ("myproject/..." -> contents).
    strip_common_root(dest, &written)
}

/// If every written path shares one leading directory, move contents up one level
/// and return the new content root. Otherwise returns `dest` itself.
fn strip_common_root(dest: &Path, written: &[PathBuf]) -> ApiResult<PathBuf> {
    let Some(first) = written.first() else {
        return Ok(dest.to_path_buf());
    };
    let Some(root) = first.components().next().and_then(|c| match c {
        Component::Normal(s) => Some(s.to_os_string()),
        _ => None,
    }) else {
        return Ok(dest.to_path_buf());
    };
    let all_under = written.iter().all(|p| p.components().next()
        .is_some_and(|c| matches!(c, Component::Normal(s) if s == root)));
    if !all_under {
        return Ok(dest.to_path_buf());
    }

    // Move everything from dest/root/* up to dest/, then remove the empty root.
    // `root` may be a plain file (zip with a single top-level entry) — only
    // strip when it is actually a directory.
    let src = dest.join(&root);
    if !src.is_dir() {
        return Ok(dest.to_path_buf());
    }
    for entry in std::fs::read_dir(&src)? {
        let entry = entry?;
        let target = dest.join(entry.file_name());
        if target.exists() {
            return Err(ApiError::BadRequest("archive has conflicting root entries".into()));
        }
        std::fs::rename(entry.path(), &target)?;
    }
    std::fs::remove_dir(&src)?;
    Ok(dest.to_path_buf())
}

/// Total uncompressed size of all regular files under `dir`.
fn dir_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(m) = e.metadata() {
                total += m.len();
            }
        }
    }
    total
}

const REPORT_EVERY: u64 = 4 << 20; // 4 MiB

/// Write the whole project dir into a zip at `out`. Entry names are
/// relative paths with forward slashes — compatible with extract_archive.
/// `on_progress` receives (uncompressed bytes packed, total bytes),
/// throttled to at most one call per REPORT_EVERY bytes.
pub fn write_archive(
    dir: &Path,
    out: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
) -> ApiResult<()> {
    use std::io::Write;
    let total = dir_bytes(dir);
    let file = std::fs::File::create(out)?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    let mut written = 0u64;
    let mut last_report = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d)?.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if !p.is_file() {
                continue;
            }
            let rel = p
                .strip_prefix(dir)
                .map_err(|_| ApiError::BadRequest("export path escape".into()))?
                .to_string_lossy()
                .replace('\\', "/");
            zip.start_file(rel, opts)
                .map_err(|e| ApiError::BadRequest(format!("zip write failed: {e}")))?;
            let mut src = std::fs::File::open(&p)?;
            let mut buf = vec![0u8; 1 << 20];
            loop {
                let n = src.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                zip.write_all(&buf[..n])?;
                written += n as u64;
                if written - last_report >= REPORT_EVERY || written >= total {
                    last_report = written;
                    on_progress(written, total);
                }
            }
        }
    }
    zip.finish()
        .map_err(|e| ApiError::BadRequest(format!("zip finalize failed: {e}")))?;
    on_progress(total, total);
    Ok(())
}

/// Find the first audio file under `root` (depth-first, deterministic order).
pub fn find_audio(root: &Path) -> Option<PathBuf> {
    const EXTS: &[&str] = &["wav", "mp3", "m4a", "flac", "ogg", "aac", "opus", "aiff"];
    let mut dirs = vec![root.to_path_buf()];
    let mut files: Vec<PathBuf> = Vec::new();
    while let Some(dir) = dirs.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                dirs.push(p);
            } else if p.extension().and_then(|e| e.to_str())
                .is_some_and(|e| EXTS.contains(&e.to_ascii_lowercase().as_str()))
            {
                files.push(p);
            }
        }
    }
    files.sort();
    files.into_iter().next()
}
