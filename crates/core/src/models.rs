//! Data models representing dumps from osu!lazer's Realm database.

use crate::skins::sanitize_name;
use serde::{Deserialize, Serialize};

/// Represents an individual file reference inside a skin or beatmap set.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NamedFile {
    /// Relative filename within the archive (e.g. "skin.ini", "audio.mp3").
    pub filename: String,

    /// SHA-256 hash identifying the file content in lazer's flat store.
    pub hash: String,
}

/// Represents a beatmap set (online or local/unsubmitted) extracted from client.realm.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BeatmapSetDump {
    /// Unique Realm UUID of the beatmap set (optional for backwards compatibility).
    #[serde(default)]
    pub id: String,

    /// The online ID of the beatmap set (<= 0 for unsubmitted/local beatmaps).
    pub online_id: i64,

    /// Beatmap title (display metadata).
    #[serde(default)]
    pub title: String,

    /// Beatmap artist (display metadata).
    #[serde(default)]
    pub artist: String,

    /// List of named files belonging to this beatmap set.
    #[serde(default)]
    pub files: Vec<NamedFile>,
}

impl BeatmapSetDump {
    /// Human-readable label for logs and progress bars.
    pub fn display_label(&self) -> String {
        let artist = self.artist.trim();
        let title = self.title.trim();
        match (artist.is_empty(), title.is_empty()) {
            (false, false) => format!("{artist} - {title}"),
            (true, false) => title.to_string(),
            (false, true) => artist.to_string(),
            (true, true) => {
                if self.online_id > 0 {
                    format!("BeatmapSet {}", self.online_id)
                } else if !self.id.is_empty() {
                    format!("LocalBeatmap {}", self.id)
                } else {
                    "Unnamed BeatmapSet".to_string()
                }
            }
        }
    }

    /// Computes a safe osu!stable-compatible folder/archive stem for this beatmap set.
    ///
    /// Online sets use `<online_id> <artist> - <title>` (matching osu!stable's convention so
    /// `installed_in_stable` recognizes them by ID). Local/unsubmitted sets use `<artist> - <title>`
    /// (falling back to their Realm UUID prefix if metadata is empty).
    pub fn target_folder_name(&self) -> String {
        let artist = self.artist.trim();
        let title = self.title.trim();
        let meta = match (artist.is_empty(), title.is_empty()) {
            (false, false) => format!("{artist} - {title}"),
            (true, false) => title.to_string(),
            (false, true) => artist.to_string(),
            (true, true) => String::new(),
        };

        let raw = if self.online_id > 0 {
            if meta.is_empty() {
                self.online_id.to_string()
            } else {
                format!("{} {}", self.online_id, meta)
            }
        } else if !meta.is_empty() {
            meta
        } else if !self.id.is_empty() {
            let short: String = self.id.chars().take(8).collect();
            format!("local_{short}")
        } else {
            "unnamed_beatmap".to_string()
        };

        // Keep path lengths safe for Windows MAX_PATH (260 chars) while preserving the leading ID.
        let sanitized = sanitize_name(&raw);
        let mut truncated = String::new();
        for ch in sanitized.chars() {
            if truncated.len() + ch.len_utf8() > 140 {
                break;
            }
            truncated.push(ch);
        }
        sanitize_name(&truncated)
    }
}

/// Represents a custom skin extracted from client.realm.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkinDump {
    /// Unique identifier of the skin.
    pub id: String,

    /// Name of the skin as shown in osu!.
    pub name: String,

    /// Creator or author of the skin.
    #[serde(default)]
    pub creator: String,

    /// List of named files (textures, sounds, ini) belonging to this skin.
    #[serde(default)]
    pub files: Vec<NamedFile>,
}
