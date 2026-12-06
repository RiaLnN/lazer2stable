//! Skin packaging (.osk) and extraction utilities.

use crate::models::SkinDump;
use anyhow::{bail, Context, Result};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use tracing::{debug, warn};
use zip::write::SimpleFileOptions;
use zip::CompressionMethod;

/// Windows reserved device names (case-insensitive).
const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Sanitizes a skin or beatmap name to be a safe directory/file name across Windows and Linux.
pub fn sanitize_name(name: &str) -> String {
    let forbidden = ['/', '\\', '<', '>', ':', '"', '|', '?', '*'];
    let sanitized: String = name
        .trim()
        .chars()
        .map(|c| {
            if forbidden.contains(&c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();

    // Windows disallows trailing dots and spaces in file and folder names
    let trimmed = sanitized
        .trim()
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace());

    if trimmed.is_empty() {
        return "unnamed_skin".to_string();
    }

    // Prefix Windows reserved device names (including with an extension like "CON.txt")
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    if WINDOWS_RESERVED_NAMES
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
    {
        return format!("_{trimmed}");
    }

    trimmed.to_string()
}

/// Allocates a unique sanitized folder/file name among a set of already-used names
/// (case-insensitive so Windows/macOS filesystems don't collide).
pub fn unique_sanitized_name(name: &str, used_lower: &mut HashSet<String>) -> String {
    let base = sanitize_name(name);
    if used_lower.insert(base.to_ascii_lowercase()) {
        return base;
    }

    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base} ({suffix})");
        if used_lower.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
        suffix += 1;
    }
}

/// Validates and normalizes an archive-relative path, rejecting traversal (`..`) or absolute paths.
/// Returns `(safe_relative_path, forward_slash_zip_name)`.
pub(crate) fn sanitize_archive_relative_path(raw: &str) -> Result<(PathBuf, String)> {
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        bail!("Path traversal attempt detected: absolute path '{raw}'");
    }

    let mut rel_path = PathBuf::new();
    let mut parts: Vec<String> = Vec::new();

    for component in Path::new(&normalized).components() {
        match component {
            Component::Normal(seg) => {
                let seg_str = seg.to_string_lossy();
                if seg_str.contains('\0') {
                    bail!("Invalid NUL byte in archive path '{raw}'");
                }
                rel_path.push(seg);
                parts.push(seg_str.into_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("Zip-Slip attempt detected: '{raw}' targets outside target directory");
            }
        }
    }

    if parts.is_empty() {
        bail!("Invalid empty archive path: '{raw}'");
    }

    Ok((rel_path, parts.join("/")))
}

/// Locates a file in osu!lazer's content-addressed store given its SHA-256 hash.
pub fn locate_lazer_file(files_dir: &Path, hash: &str) -> Option<PathBuf> {
    if hash.is_empty() || !hash.is_ascii() || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }

    // Modern lazer path: files/<first_char>/<first_two_chars>/<hash>
    if hash.len() >= 2 {
        let p1 = files_dir.join(&hash[0..1]).join(&hash[0..2]).join(hash);
        if p1.is_file() {
            return Some(p1);
        }

        // Alternative lazer path: files/<first_char>/<hash>
        let p2 = files_dir.join(&hash[0..1]).join(hash);
        if p2.is_file() {
            return Some(p2);
        }
    }

    // Flat path: files/<hash>
    let p3 = files_dir.join(hash);
    if p3.is_file() {
        return Some(p3);
    }

    None
}

/// Exports a single skin: creates an .osk archive and/or unpacks it into stable's Skins directory.
pub fn export_skin(
    skin: &SkinDump,
    lazer_files_dir: &Path,
    out_osk_path: Option<&Path>,
    target_skins_dir: Option<&Path>,
) -> Result<()> {
    let safe_name = sanitize_name(&skin.name);
    export_skin_as(
        skin,
        &safe_name,
        lazer_files_dir,
        out_osk_path,
        target_skins_dir,
    )
}

/// Exports a single skin using an explicit sanitized folder name (useful to avoid name collisions).
pub fn export_skin_as(
    skin: &SkinDump,
    folder_name: &str,
    lazer_files_dir: &Path,
    out_osk_path: Option<&Path>,
    target_skins_dir: Option<&Path>,
) -> Result<()> {
    let safe_folder_name = sanitize_name(folder_name);

    // Pre-validate all file paths before touching the filesystem so malicious entries
    // never create directories outside the destination.
    let mut validated_files = Vec::with_capacity(skin.files.len());
    for named_file in &skin.files {
        let (rel_path, zip_name) = sanitize_archive_relative_path(&named_file.filename)?;
        validated_files.push((named_file, rel_path, zip_name));
    }

    // 1. Pack into .osk (ZIP archive) if requested
    if let Some(osk_path) = out_osk_path {
        if let Some(parent) = osk_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }

        let osk_file = File::create(osk_path)
            .with_context(|| format!("Failed to create .osk file at {}", osk_path.display()))?;
        let mut zip = zip::ZipWriter::new(BufWriter::new(osk_file));
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .unix_permissions(0o644);

        let mut buffer = Vec::new();
        for (named_file, _, zip_name) in &validated_files {
            if let Some(source_path) = locate_lazer_file(lazer_files_dir, &named_file.hash) {
                zip.start_file(zip_name, options)?;
                buffer.clear();
                let mut f = File::open(&source_path)?;
                f.read_to_end(&mut buffer)?;
                zip.write_all(&buffer)?;
            } else {
                warn!(
                    "Skin '{}': file '{}' with hash '{}' not found in lazer storage",
                    skin.name, named_file.filename, named_file.hash
                );
            }
        }
        zip.finish()?;
        debug!("Successfully packaged .osk for skin '{}'", skin.name);
    }

    // 2. Unpack directly to stable's Skins directory if requested
    if let Some(skins_dir) = target_skins_dir {
        let dest_folder = skins_dir.join(&safe_folder_name);
        fs::create_dir_all(&dest_folder)?;
        let canonical_dest = dest_folder.canonicalize()?;

        for (named_file, rel_path, _) in &validated_files {
            let target_file_path = dest_folder.join(rel_path);

            if let Some(parent) = target_file_path.parent() {
                fs::create_dir_all(parent)?;
                let canonical_parent = parent.canonicalize()?;
                if !canonical_parent.starts_with(&canonical_dest) {
                    bail!(
                        "Zip-Slip attempt detected: file '{}' targets outside skin directory",
                        named_file.filename
                    );
                }
            }

            if let Some(source_path) = locate_lazer_file(lazer_files_dir, &named_file.hash) {
                fs::copy(&source_path, &target_file_path)?;
            } else {
                warn!(
                    "Skin '{}': file '{}' missing for unpack",
                    skin.name, named_file.filename
                );
            }
        }
        debug!(
            "Successfully unpacked skin '{}' to {}",
            skin.name,
            dest_folder.display()
        );
    }

    Ok(())
}
