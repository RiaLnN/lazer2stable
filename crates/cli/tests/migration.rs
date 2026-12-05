#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const MAP: &[u8] = b"osu file format v14\n";
const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lazer2stable-cli-test-{}-{now}-{id}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        let fixture = Self(path);
        fs::create_dir(fixture.0.join("files")).unwrap();
        fs::write(fixture.0.join("client.realm"), []).unwrap();
        // Empty source list makes the network failure test deterministic and keeps all tests offline.
        let mut config = lazer2stable_core::config::Config::default();
        config.paths.bridge_binary = Some("./bridge.sh".into());
        config.paths.cache_dir = "cache".into();
        config.beatmaps.sources.clear();
        config.save(&fixture.0.join("config.toml")).unwrap();
        let script = format!(
            r#"#!/bin/sh
[ "$1" = dump-beatmaps ] || exit 2
cat <<'JSON'
[{{"online_id":42,"title":"Fixture","artist":"Fixture","files":[{{"filename":"fixture.osu","hash":"{HASH}"}}]}}]
JSON
"#
        );
        let bridge = fixture.0.join("bridge.sh");
        fs::write(&bridge, script).unwrap();
        fs::set_permissions(bridge, fs::Permissions::from_mode(0o700)).unwrap();
        fixture
    }

    fn migrate(&self, source_mode: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_lazer2stable-cli"))
            .current_dir(&self.0)
            .args([
                "--config",
                "config.toml",
                "--lazer-dir",
                ".",
                "--stable-dir",
                "stable",
                "--songs-dir",
                "stable/Songs",
                "--beatmaps-only",
                "--mode",
                "extract",
                "--source-mode",
                source_mode,
            ])
            .output()
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn local_mode_builds_and_extracts_a_map_with_no_mirrors() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join("files").join(HASH), MAP).unwrap();
    let output = fixture.migrate("local");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(fixture.0.join("cache/osz/local/42.osz").is_file());
    assert_eq!(
        fs::read(fixture.0.join("stable/Songs/42/fixture.osu")).unwrap(),
        MAP
    );
}

#[test]
fn missing_local_file_returns_failure_and_does_not_deliver_a_map() {
    let fixture = Fixture::new();
    let output = fixture.migrate("local");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing from the local lazer store"));
    assert!(!fixture.0.join("stable/Songs/42").exists());
    assert!(!fixture.0.join("cache/osz/local/42.osz").exists());
}

#[test]
fn network_download_failure_returns_a_nonzero_exit_code() {
    let fixture = Fixture::new();
    let output = fixture.migrate("network");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Download failed"));
}
