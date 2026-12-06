//! Operating system path auto-detection for osu!lazer and osu!stable.

use directories::BaseDirs;
use std::path::{Path, PathBuf};

/// Attempts to detect the default installation directory for osu!lazer.
pub fn detect_lazer_dir() -> Option<PathBuf> {
    let base_dirs = BaseDirs::new()?;
    let mut candidates = Vec::new();

    #[cfg(target_os = "windows")]
    {
        // On Windows: %APPDATA%\osu
        candidates.push(base_dirs.config_dir().join("osu"));
    }

    #[cfg(target_os = "linux")]
    {
        // 1. Native Linux: ~/.local/share/osu
        candidates.push(base_dirs.data_dir().join("osu"));

        // 2. Flatpak: ~/.var/app/sh.ppy.osu/data/osu
        let home = base_dirs.home_dir();
        candidates.push(home.join(".var/app/sh.ppy.osu/data/osu"));
    }

    #[cfg(target_os = "macos")]
    {
        // macOS: ~/Library/Application Support/osu
        candidates.push(base_dirs.data_dir().join("osu"));
    }

    // Prefer a candidate that actually contains client.realm so an empty directory
    // (e.g. ~/.local/share/osu) does not shadow a real Flatpak installation.
    if let Some(dir) = candidates
        .iter()
        .find(|dir| default_realm_path(dir).is_file())
    {
        return Some(dir.clone());
    }

    candidates.into_iter().find(|dir| dir.exists())
}

/// Attempts to detect the default installation directory for osu!stable.
pub fn detect_stable_dir() -> Option<PathBuf> {
    let base_dirs = BaseDirs::new()?;

    #[cfg(target_os = "windows")]
    {
        // On Windows: %LOCALAPPDATA%\osu!
        let local_app_data = base_dirs.data_local_dir();
        let dir = local_app_data.join("osu!");
        if dir.exists() {
            return Some(dir);
        }
    }

    #[cfg(target_os = "linux")]
    {
        let home = base_dirs.home_dir();
        let candidates = [
            home.join(".local/share/osu-wine/osu!"),
            home.join(".wine/drive_c/osu!"),
            home.join(".wine/drive_c/Program Files/osu!"),
            home.join(".wine/drive_c/users")
                .join(whoami())
                .join("AppData/Local/osu!"),
            home.join(".local/share/osu-stable"),
            home.join(".osu"),
        ];

        for candidate in candidates {
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }

    None
}

/// Resolves the default client.realm path from the lazer directory.
pub fn default_realm_path(lazer_dir: &Path) -> PathBuf {
    lazer_dir.join("client.realm")
}

/// Resolves the default Songs directory from the stable directory.
pub fn default_songs_dir(stable_dir: &Path) -> PathBuf {
    stable_dir.join("Songs")
}

/// Resolves the default Skins directory from the stable directory.
pub fn default_skins_dir(stable_dir: &Path) -> PathBuf {
    stable_dir.join("Skins")
}

/// Resolves the default osu!.exe executable path from the stable directory.
pub fn default_stable_exe(stable_dir: &Path) -> PathBuf {
    stable_dir.join("osu!.exe")
}

#[cfg(target_os = "linux")]
fn whoami() -> String {
    std::env::var("USER").unwrap_or_else(|_| "user".to_string())
}
