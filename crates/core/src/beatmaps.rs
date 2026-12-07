//! Local beatmap copying, .osz assembly, and installation utilities.

use crate::models::BeatmapSetDump;
use crate::skins::{locate_lazer_file, sanitize_archive_relative_path, sanitize_name};
use anyhow::{bail, Context, Result};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use tracing::{debug, warn};
use zip::write::SimpleFileOptions;
use zip::CompressionMethod;
use zip::ZipArchive;

static STAGE_COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Video extensions skipped when `no_video` is enabled.
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "avi", "flv", "mkv", "webm", "wmv", "mov", "m4v"];

fn is_video_file(filename: &str) -> bool {
    Path::new(filename)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            VIDEO_EXTENSIONS
                .iter()
                .any(|video_ext| ext.eq_ignore_ascii_case(video_ext))
        })
}

/// Snapshot of beatmaps already installed in osu!stable's `Songs/` directory.
#[derive(Debug, Default)]
pub struct InstalledBeatmaps {
    /// Online beatmap set IDs parsed from folder prefixes (`<id>` or `<id> <name>`).
    pub online_ids: HashSet<i64>,
    /// Lowercased directory names (used to recognize local/unsubmitted beatmap folders).
    pub folder_names_lower: HashSet<String>,
}

impl InstalledBeatmaps {
    /// Scans osu!stable's `Songs/` directory and indexes installed beatmap sets.
    pub fn scan(songs_dir: &Path) -> Self {
        let mut installed = Self::default();

        let Ok(entries) = fs::read_dir(songs_dir) else {
            return installed;
        };

        for entry in entries.flatten() {
            // Use `path().is_dir()` so symlinked song directories are recognized on Linux/Wine.
            if entry.path().is_dir() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                installed.folder_names_lower.insert(name_str.to_lowercase());

                // osu!stable song folders are named either "<id>" or "<id> <artist> - <title>".
                // Requiring end-of-string or a space after the ID avoids false positives like "2024_pack".
                let id_str = name_str.split(' ').next().unwrap_or("");
                if !id_str.is_empty() && id_str.bytes().all(|b| b.is_ascii_digit()) {
                    if let Ok(id) = id_str.parse::<i64>() {
                        if id > 0 {
                            installed.online_ids.insert(id);
                        }
                    }
                }
            }
        }

        installed
    }

    /// Returns `true` if the given beatmap set is already present in `Songs/`.
    pub fn contains(&self, set: &BeatmapSetDump) -> bool {
        if set.online_id > 0 && self.online_ids.contains(&set.online_id) {
            return true;
        }
        let target_lower = set.target_folder_name().to_lowercase();
        self.folder_names_lower.contains(&target_lower)
    }
}

/// Scans the given Songs directory in osu!stable and returns a set of all installed online beatmap set IDs.
pub fn installed_in_stable(songs_dir: &Path) -> HashSet<i64> {
    InstalledBeatmaps::scan(songs_dir).online_ids
}

/// Validates a beatmap set's local metadata and resolves all required files in osu!lazer's store.
fn validate_and_resolve_files(
    set: &BeatmapSetDump,
    files_dir: &Path,
    no_video: bool,
) -> Result<Vec<(PathBuf, PathBuf, String)>> {
    if !set.files.iter().any(|file| {
        Path::new(&file.filename)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("osu"))
    }) {
        bail!(
            "Beatmap set '{}' has no .osu files in its local metadata",
            set.display_label()
        );
    }

    let mut resolved = Vec::with_capacity(set.files.len());
    for file in &set.files {
        if no_video && is_video_file(&file.filename) {
            continue;
        }
        let (rel_path, zip_name) = sanitize_archive_relative_path(&file.filename)?;
        let Some(source_path) = locate_lazer_file(files_dir, &file.hash) else {
            bail!(
                "File '{}' is missing from the local lazer store",
                file.filename
            );
        };
        resolved.push((source_path, rel_path, zip_name));
    }

    Ok(resolved)
}

/// Copies a beatmap set directly from osu!lazer's `files/` store into osu!stable's `Songs/` directory.
///
/// Validates all files first, copies into a temporary staging folder with Zip-Slip protection,
/// and atomically renames into place so failures never leave partial folders behind.
pub fn copy_to_songs(
    set: &BeatmapSetDump,
    files_dir: &Path,
    songs_dir: &Path,
    folder_name: &str,
    no_video: bool,
) -> Result<PathBuf> {
    let resolved = validate_and_resolve_files(set, files_dir, no_video)?;
    let safe_folder = sanitize_name(folder_name);

    fs::create_dir_all(songs_dir)?;

    let counter = STAGE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let staging_dir = songs_dir.join(format!(".copy-{}-{counter}.tmp", std::process::id()));
    fs::create_dir_all(&staging_dir)?;

    let copy_result = (|| -> Result<()> {
        let canonical_target = staging_dir.canonicalize()?;

        for (source_path, rel_path, _) in &resolved {
            let out_path = staging_dir.join(rel_path);
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
                let canonical_parent = parent.canonicalize()?;
                if !canonical_parent.starts_with(&canonical_target) {
                    bail!(
                        "Zip-Slip attempt detected: '{}' targets outside beatmap directory",
                        rel_path.display()
                    );
                }
            }
            fs::copy(source_path, &out_path).with_context(|| {
                format!(
                    "Failed to copy '{}' to '{}'",
                    source_path.display(),
                    out_path.display()
                )
            })?;
        }

        Ok(())
    })();

    if let Err(err) = copy_result {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err);
    }

    let target_dir = songs_dir.join(&safe_folder);
    if target_dir.exists() {
        fs::remove_dir_all(&target_dir)?;
    }

    if let Err(err) = fs::rename(&staging_dir, &target_dir) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err).context("Failed to finalize beatmap folder in Songs/");
    }

    debug!(
        "Copied beatmap '{}' ({} files) to {}",
        set.display_label(),
        resolved.len(),
        target_dir.display()
    );
    Ok(target_dir)
}

/// Extracts a .osz (ZIP) archive into stable's Songs directory with Zip-Slip protection.
///
/// Validates the archive and extracts into a temporary sibling folder first, then moves it
/// into place so failed or corrupt archives never leave an empty `Songs/<id>` folder behind.
pub fn extract_to_songs(osz_path: &Path, songs_dir: &Path, id: i64) -> Result<PathBuf> {
    let file = File::open(osz_path)
        .with_context(|| format!("Failed to open .osz archive at {}", osz_path.display()))?;
    let mut archive = ZipArchive::new(file).with_context(|| {
        format!(
            "Invalid or corrupted .osz archive at {}",
            osz_path.display()
        )
    })?;

    fs::create_dir_all(songs_dir)?;

    let counter = STAGE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let staging_dir = songs_dir.join(format!(
        ".extract-{}-{}-{}",
        id,
        std::process::id(),
        counter
    ));
    fs::create_dir_all(&staging_dir)?;

    let extract_result = (|| -> Result<()> {
        let canonical_target = staging_dir.canonicalize()?;

        for i in 0..archive.len() {
            let mut member = archive.by_index(i)?;
            let raw_name = member.name()?.into_owned();

            if member.is_dir() {
                if let Ok((rel_path, _)) = sanitize_archive_relative_path(&raw_name) {
                    let out_path = staging_dir.join(rel_path);
                    fs::create_dir_all(&out_path)?;
                }
                continue;
            }

            let (rel_path, _) = sanitize_archive_relative_path(&raw_name)?;
            let out_path = staging_dir.join(rel_path);

            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
                let canonical_parent = parent.canonicalize()?;
                if !canonical_parent.starts_with(&canonical_target) {
                    bail!("Zip-Slip attempt detected: '{raw_name}'");
                }
            }

            let mut outfile = File::create(&out_path)?;
            std::io::copy(&mut member, &mut outfile)?;
        }

        Ok(())
    })();

    if let Err(err) = extract_result {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err);
    }

    let target_dir = songs_dir.join(id.to_string());
    if target_dir.exists() {
        fs::remove_dir_all(&target_dir)?;
    }

    if let Err(err) = fs::rename(&staging_dir, &target_dir) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err).context("Failed to finalize extracted beatmap directory");
    }

    Ok(target_dir)
}

/// Assembles a .osz (ZIP archive) directly from files in osu!lazer's content-addressed storage.
pub fn assemble_from_lazer(
    set: &BeatmapSetDump,
    lazer_files_dir: &Path,
    target_osz: &Path,
) -> Result<PathBuf> {
    assemble_from_lazer_filtered(set, lazer_files_dir, target_osz, false)
}

/// Assembles a .osz (ZIP archive) directly from lazer storage, optionally skipping video files.
pub fn assemble_from_lazer_filtered(
    set: &BeatmapSetDump,
    lazer_files_dir: &Path,
    target_osz: &Path,
    no_video: bool,
) -> Result<PathBuf> {
    if let Some(parent) = target_osz.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }

    let file = File::create(target_osz)?;
    let mut zip = zip::ZipWriter::new(BufWriter::new(file));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);

    let mut buffer = Vec::new();
    for named_file in &set.files {
        if no_video && is_video_file(&named_file.filename) {
            continue;
        }

        let (_, clean_filename) = sanitize_archive_relative_path(&named_file.filename)?;
        if let Some(source_path) = locate_lazer_file(lazer_files_dir, &named_file.hash) {
            zip.start_file(&clean_filename, options)?;
            buffer.clear();
            let mut f = File::open(&source_path)?;
            f.read_to_end(&mut buffer)?;
            zip.write_all(&buffer)?;
        } else {
            warn!(
                "Beatmap set {}: file '{}' with hash '{}' missing in lazer storage",
                set.display_label(),
                named_file.filename,
                named_file.hash
            );
        }
    }

    zip.finish()?;
    debug!(
        "Successfully assembled local .osz for '{}'",
        set.display_label()
    );
    Ok(target_osz.to_path_buf())
}

/// Strictly validates local beatmap metadata & storage files and atomically builds `<cache_dir>/osz/<stem>.osz`.
///
/// Refuses to produce a partial or empty archive if any required file is missing.
pub fn assemble_local_osz(
    set: &BeatmapSetDump,
    files_dir: &Path,
    cache_dir: &Path,
    archive_stem: &str,
    no_video: bool,
) -> Result<PathBuf> {
    let _ = validate_and_resolve_files(set, files_dir, no_video)?;

    let safe_stem = sanitize_name(archive_stem);
    let dir = cache_dir.join("osz");
    let target = dir.join(format!("{safe_stem}.osz"));
    let counter = STAGE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let partial = dir.join(format!(
        "{safe_stem}.{}.{counter}.osz.part",
        std::process::id()
    ));

    let result = assemble_from_lazer_filtered(set, files_dir, &partial, no_video).and_then(|_| {
        if target.exists() {
            let _ = fs::remove_file(&target);
        }
        fs::rename(&partial, &target).context("Failed to publish local archive")
    });
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result?;
    Ok(target)
}

/// Opens a .osz file in osu!stable via direct executable invocation or system file association.
pub fn open_in_stable(osz_path: &Path, stable_exe: Option<&Path>) -> Result<()> {
    #[cfg(target_os = "windows")]
    if let Some(exe) = stable_exe {
        if exe.is_file() {
            std::process::Command::new(exe).arg(osz_path).spawn()?;
            return Ok(());
        }
    }

    #[cfg(not(target_os = "windows"))]
    if let Some(exe) = stable_exe {
        let is_windows_exe = exe
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        if exe.is_file() && !is_windows_exe {
            std::process::Command::new(exe).arg(osz_path).spawn()?;
            return Ok(());
        }
    }

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(osz_path)
            .spawn()?;
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        // Try xdg-open on Linux
        std::process::Command::new("xdg-open")
            .arg(osz_path)
            .spawn()?;
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(osz_path).spawn()?;
        return Ok(());
    }

    #[allow(unreachable_code)]
    Ok(())
}
