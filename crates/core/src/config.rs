//! Configuration management for lazer2stable.

use crate::detector;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Root configuration structure.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub paths: PathsConfig,
    pub beatmaps: BeatmapsConfig,
    pub skins: SkinsConfig,
}

impl Default for Config {
    fn default() -> Self {
        let lazer_dir = detector::detect_lazer_dir();
        let stable_dir = detector::detect_stable_dir();

        Self {
            paths: PathsConfig {
                lazer_dir,
                stable_dir,
                realm_path: None,
                songs_dir: None,
                skins_dir: None,
                cache_dir: default_cache_dir(),
                bridge_binary: None,
            },
            beatmaps: BeatmapsConfig::default(),
            skins: SkinsConfig::default(),
        }
    }
}

fn default_cache_dir() -> PathBuf {
    PathBuf::from("cache")
}

/// Paths configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PathsConfig {
    /// Directory of osu!lazer containing client.realm and files/.
    pub lazer_dir: Option<PathBuf>,

    /// Directory of osu!stable containing osu!.exe, Songs/, and Skins/.
    pub stable_dir: Option<PathBuf>,

    /// Path to client.realm. If None, resolves to lazer_dir/client.realm.
    pub realm_path: Option<PathBuf>,

    /// Path to Songs directory in stable. If None, resolves to stable_dir/Songs.
    pub songs_dir: Option<PathBuf>,

    /// Path to Skins directory in stable. If None, resolves to stable_dir/Skins.
    pub skins_dir: Option<PathBuf>,

    /// Directory used for caching downloaded .osz archives and temporary files.
    pub cache_dir: PathBuf,

    /// Optional explicit path to compiled realm-bridge executable.
    pub bridge_binary: Option<PathBuf>,
}

impl Default for PathsConfig {
    fn default() -> Self {
        Self {
            lazer_dir: None,
            stable_dir: None,
            realm_path: None,
            songs_dir: None,
            skins_dir: None,
            cache_dir: default_cache_dir(),
            bridge_binary: None,
        }
    }
}

impl PathsConfig {
    /// Resolves effective `(lazer_dir, realm_path)`, deriving `lazer_dir` from `realm_path.parent()`
    /// if `realm_path` is explicitly provided without `lazer_dir`.
    pub fn resolve_lazer_paths(&self) -> (Option<PathBuf>, Option<PathBuf>) {
        let lazer_dir = self
            .lazer_dir
            .clone()
            .or_else(|| {
                self.realm_path
                    .as_ref()
                    .and_then(|p| p.parent())
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(Path::to_path_buf)
            })
            .or_else(detector::detect_lazer_dir);

        let realm_path = self
            .realm_path
            .clone()
            .or_else(|| lazer_dir.as_deref().map(detector::default_realm_path));

        (lazer_dir, realm_path)
    }

    /// Resolves effective `(stable_dir, songs_dir, skins_dir)`.
    pub fn resolve_stable_paths(&self) -> (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) {
        let stable_dir = self.stable_dir.clone().or_else(detector::detect_stable_dir);
        let stable_ref = stable_dir.as_deref();

        let songs_dir = self
            .songs_dir
            .clone()
            .or_else(|| stable_ref.map(detector::default_songs_dir));
        let skins_dir = self
            .skins_dir
            .clone()
            .or_else(|| stable_ref.map(detector::default_skins_dir));

        (stable_dir, songs_dir, skins_dir)
    }
}

/// Beatmap migration configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BeatmapsConfig {
    /// Whether beatmap migration is enabled.
    pub enabled: bool,

    /// Beatmap source mode: "network" (online mirrors) or "local" (direct extraction from lazer store).
    pub source_mode: String,

    /// Beatmap delivery mode: "extract" (unpack to Songs/) or "open" (launch via osu!.exe).
    pub delivery_mode: String,

    /// Whether to skip downloading video files to save bandwidth and storage.
    pub no_video: bool,

    /// Whether to skip beatmaps that are already installed in stable's Songs directory.
    pub skip_existing: bool,

    /// Concurrency limit for simultaneous network downloads.
    pub concurrency: usize,

    /// Prioritized list of download mirror sources (e.g. "catboy", "nerinyan", "osudirect").
    pub sources: Vec<String>,

    /// Optional osu_session cookie for official website downloading.
    pub osu_session: Option<String>,
}

impl Default for BeatmapsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            source_mode: "network".to_string(),
            delivery_mode: "extract".to_string(),
            no_video: false,
            skip_existing: true,
            concurrency: 4,
            sources: vec![
                "catboy".to_string(),
                "nerinyan".to_string(),
                "osudirect".to_string(),
            ],
            osu_session: None,
        }
    }
}

/// Skin migration configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SkinsConfig {
    /// Whether skin migration is enabled.
    pub enabled: bool,

    /// Whether to package and save exported skins as standalone .osk archives.
    pub export_as_osk: bool,

    /// Whether to directly unpack exported skins into stable's Skins directory.
    pub unpack_to_stable: bool,
}

impl Default for SkinsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            export_as_osk: true,
            unpack_to_stable: true,
        }
    }
}

impl Config {
    /// Loads configuration from the given file path, or creates and saves default if it does not exist.
    pub fn load_or_default(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            let config = Self::default();
            config.save(path)?;
            return Ok(config);
        }

        let content = fs::read_to_string(path)?;
        let config: Config = toml::from_str(&content)?;
        Ok(config)
    }

    /// Loads configuration from the given file path, or returns default without writing to disk.
    pub fn load_without_saving(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let content = fs::read_to_string(path)?;
        let config: Config = toml::from_str(&content)?;
        Ok(config)
    }

    /// Saves configuration to the specified file path.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let serialized = toml::to_string_pretty(self)?;
        fs::write(path, serialized)?;
        Ok(())
    }
}
