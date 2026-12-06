//! HTTP download manager and mirror rotation for beatmap .osz files.

use anyhow::{bail, Context, Result};
use reqwest::header::{REFERER, RETRY_AFTER};
use reqwest::{Client, StatusCode};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::time::sleep;
use tracing::{debug, info, warn};
use zip::ZipArchive;

static PART_COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Builds the download URL for a given source and beatmap set ID.
pub fn build_download_url(source: &str, id: i64, no_video: bool) -> Option<String> {
    let lower = source.to_ascii_lowercase();
    match lower.as_str() {
        "catboy" => {
            if no_video {
                Some(format!("https://catboy.best/d/{}?noVideo=1", id))
            } else {
                Some(format!("https://catboy.best/d/{}", id))
            }
        }
        "nerinyan" => {
            if no_video {
                Some(format!("https://api.nerinyan.moe/d/{}?noVideo=1", id))
            } else {
                Some(format!("https://api.nerinyan.moe/d/{}", id))
            }
        }
        "osudirect" => {
            if no_video {
                Some(format!("https://api.osu.direct/d/{}?noVideo=1", id))
            } else {
                Some(format!("https://api.osu.direct/d/{}", id))
            }
        }
        "official" => {
            if no_video {
                Some(format!(
                    "https://osu.ppy.sh/beatmapsets/{}/download?noVideo=1",
                    id
                ))
            } else {
                Some(format!("https://osu.ppy.sh/beatmapsets/{}/download", id))
            }
        }
        // Preserve original casing for custom URL templates (paths and query params may be case-sensitive).
        _ if source.contains("{id}") => Some(source.replace("{id}", &id.to_string())),
        _ => None,
    }
}

/// Checks whether a file on disk is a non-trivial, valid ZIP (.osz) archive.
pub fn is_valid_osz_file(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() || meta.len() < 1024 {
        return false;
    }

    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    if file.read_exact(&mut magic).is_err() || &magic != b"PK\x03\x04" {
        return false;
    }

    let Ok(file) = File::open(path) else {
        return false;
    };
    ZipArchive::new(file).is_ok()
}

/// Creates a tuned HTTP client with standard timeouts and headers.
pub fn create_http_client(osu_session: Option<&str>) -> Result<Client> {
    let mut builder = Client::builder()
        .user_agent(concat!(
            "lazer2stable/",
            env!("CARGO_PKG_VERSION"),
            " (Rust; +https://github.com/RiaLnN/lazer2stable)"
        ))
        // Use read_timeout instead of total timeout so large beatmaps with videos
        // do not time out while actively transferring data.
        .read_timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(15));

    if let Some(session) = osu_session {
        if !session.trim().is_empty() {
            let cookie = format!(
                "osu_session={}; Domain=osu.ppy.sh; Path=/; Secure; HttpOnly",
                session.trim()
            );
            let url = "https://osu.ppy.sh".parse::<reqwest::Url>()?;
            let jar = reqwest::cookie::Jar::default();
            jar.add_cookie_str(&cookie, &url);
            builder = builder.cookie_provider(std::sync::Arc::new(jar));
        }
    }

    builder.build().context("Failed to build HTTP client")
}

async fn sleep_cancellable(duration: Duration, cancel: Option<&AtomicBool>) -> bool {
    if let Some(flag) = cancel {
        let step = Duration::from_millis(200);
        let mut remaining = duration;
        while !remaining.is_zero() {
            if flag.load(Ordering::SeqCst) {
                return true;
            }
            let chunk = remaining.min(step);
            sleep(chunk).await;
            remaining = remaining.saturating_sub(chunk);
        }
        flag.load(Ordering::SeqCst)
    } else {
        sleep(duration).await;
        false
    }
}

/// Downloads a beatmap set by ID, rotating through mirror sources and handling rate limits.
pub async fn download_beatmap(
    client: &Client,
    id: i64,
    sources: &[String],
    no_video: bool,
    out_cache_dir: &Path,
    max_retries: usize,
) -> Result<PathBuf> {
    download_beatmap_cancellable(
        client,
        id,
        sources,
        no_video,
        out_cache_dir,
        max_retries,
        None,
    )
    .await
}

/// Downloads a beatmap set by ID with cooperative cancellation support.
pub async fn download_beatmap_cancellable(
    client: &Client,
    id: i64,
    sources: &[String],
    no_video: bool,
    out_cache_dir: &Path,
    max_retries: usize,
    cancel: Option<&AtomicBool>,
) -> Result<PathBuf> {
    fs::create_dir_all(out_cache_dir)?;
    let target_osz = out_cache_dir.join(format!("{}.osz", id));

    // If already downloaded and confirmed to be a valid ZIP archive, return immediately.
    if is_valid_osz_file(&target_osz) {
        debug!("Beatmap {} already exists in cache", id);
        return Ok(target_osz);
    }

    let counter = PART_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_osz = out_cache_dir.join(format!(
        "{}.{}.{}.osz.part",
        id,
        std::process::id(),
        counter
    ));
    let mut last_errors = Vec::new();

    for attempt in 0..max_retries {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            let _ = fs::remove_file(&temp_osz);
            bail!("Download cancelled");
        }

        for source_name in sources {
            if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                let _ = fs::remove_file(&temp_osz);
                bail!("Download cancelled");
            }

            let Some(url) = build_download_url(source_name, id, no_video) else {
                continue;
            };

            debug!(
                "Attempting download of map {} from {} (attempt {})",
                id,
                source_name,
                attempt + 1
            );

            let mut req = client.get(&url);
            if source_name.eq_ignore_ascii_case("official") {
                req = req.header(REFERER, format!("https://osu.ppy.sh/beatmapsets/{}", id));
            }

            match req.send().await {
                Ok(mut response) => {
                    let status = response.status();
                    if status == StatusCode::TOO_MANY_REQUESTS {
                        let retry_after_secs = response
                            .headers()
                            .get(RETRY_AFTER)
                            .and_then(|val| val.to_str().ok())
                            .and_then(|val| val.parse::<u64>().ok())
                            .unwrap_or(5);

                        let wait_time = Duration::from_secs(retry_after_secs.min(60));
                        last_errors.push(format!("{}: HTTP 429 Too Many Requests", source_name));
                        warn!(
                            "Rate limited (429) on {}. Sleeping for {}s",
                            source_name,
                            wait_time.as_secs()
                        );
                        if sleep_cancellable(wait_time, cancel).await {
                            let _ = fs::remove_file(&temp_osz);
                            bail!("Download cancelled");
                        }
                        continue;
                    }

                    if status.is_success() {
                        let write_outcome = async {
                            let file = File::create(&temp_osz)?;
                            let mut writer = BufWriter::new(file);
                            let mut total_bytes: usize = 0;

                            while let Some(chunk) = response.chunk().await? {
                                if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                                    bail!("Download cancelled");
                                }
                                writer.write_all(&chunk)?;
                                total_bytes += chunk.len();
                            }

                            writer.flush()?;
                            // Explicitly drop writer and inner File handle before validation/rename
                            // so Windows does not reject renaming an open file.
                            drop(writer);
                            Ok::<usize, anyhow::Error>(total_bytes)
                        }
                        .await;

                        match write_outcome {
                            Ok(total_bytes) => {
                                if !is_valid_osz_file(&temp_osz) {
                                    let _ = fs::remove_file(&temp_osz);
                                    last_errors.push(format!(
                                        "{}: invalid or truncated .osz payload ({} bytes)",
                                        source_name, total_bytes
                                    ));
                                    continue;
                                }

                                if target_osz.exists() {
                                    let _ = fs::remove_file(&target_osz);
                                }
                                fs::rename(&temp_osz, &target_osz)?;
                                info!(
                                    "Successfully downloaded beatmap {} from {}",
                                    id, source_name
                                );
                                return Ok(target_osz);
                            }
                            Err(err) => {
                                let _ = fs::remove_file(&temp_osz);
                                if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                                    bail!("Download cancelled");
                                }
                                last_errors.push(format!("{}: stream error: {}", source_name, err));
                                continue;
                            }
                        }
                    } else if status == StatusCode::NOT_FOUND {
                        last_errors.push(format!("{}: 404 Not Found", source_name));
                    } else {
                        last_errors.push(format!("{}: HTTP {}", source_name, status));
                    }
                }
                Err(err) => {
                    last_errors.push(format!("{}: {}", source_name, err));
                }
            }
        }

        // Backoff between retry rounds
        if attempt + 1 < max_retries {
            let shift = (attempt as u32).min(10);
            let backoff = Duration::from_millis(500u64.saturating_mul(1u64 << shift));
            if sleep_cancellable(backoff, cancel).await {
                let _ = fs::remove_file(&temp_osz);
                bail!("Download cancelled");
            }
        }
    }

    if temp_osz.exists() {
        let _ = fs::remove_file(&temp_osz);
    }

    let reason = if last_errors.is_empty() {
        "no download sources configured".to_string()
    } else {
        last_errors.join("; ")
    };

    bail!("Failed to download beatmap {}: {}", id, reason)
}
