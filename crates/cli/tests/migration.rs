#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const MAP: &[u8] = b"osu file format v14\n";
const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const VID_HASH: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new(dump_json: &str) -> Self {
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

        let mut config = lazer2stable_core::config::Config::default();
        config.paths.bridge_binary = Some("./bridge.sh".into());
        config.paths.cache_dir = "cache".into();
        config.save(&fixture.0.join("config.toml")).unwrap();

        let script = format!(
            r#"#!/bin/sh
[ "$1" = dump-beatmaps ] || exit 2
cat <<'JSON'
{dump_json}
JSON
"#
        );
        let bridge = fixture.0.join("bridge.sh");
        fs::write(&bridge, script).unwrap();
        fs::set_permissions(bridge, fs::Permissions::from_mode(0o700)).unwrap();
        fixture
    }

    fn migrate(&self, extra_args: &[&str]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lazer2stable-cli"));
        cmd.current_dir(&self.0).args([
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
        ]);
        cmd.args(extra_args);
        cmd.output().unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn local_copy_transfers_online_and_unsubmitted_maps() {
    let json = format!(
        r#"[
            {{"id":"u1","online_id":42,"title":"Fixture","artist":"Artist","files":[{{"filename":"fixture.osu","hash":"{HASH}"}},{{"filename":"clip.mp4","hash":"{VID_HASH}"}}]}},
            {{"id":"u2","online_id":-1,"title":"Unsubmitted","artist":"Mapper","files":[{{"filename":"local.osu","hash":"{HASH}"}}]}}
        ]"#
    );
    let fixture = Fixture::new(&json);
    fs::write(fixture.0.join("files").join(HASH), MAP).unwrap();
    fs::write(fixture.0.join("files").join(VID_HASH), b"video").unwrap();

    let output = fixture.migrate(&["--no-video"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let online_dir = fixture.0.join("stable/Songs/42 Artist - Fixture");
    assert_eq!(fs::read(online_dir.join("fixture.osu")).unwrap(), MAP);
    assert!(!online_dir.join("clip.mp4").exists());

    let local_dir = fixture.0.join("stable/Songs/Mapper - Unsubmitted");
    assert_eq!(fs::read(local_dir.join("local.osu")).unwrap(), MAP);
}

#[test]
fn missing_local_file_returns_failure_and_does_not_deliver_a_map() {
    let json = format!(
        r#"[{{"id":"u1","online_id":42,"title":"Fixture","artist":"Artist","files":[{{"filename":"fixture.osu","hash":"{HASH}"}}]}}]"#
    );
    let fixture = Fixture::new(&json);
    let output = fixture.migrate(&[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing from the local lazer store"));
    assert!(!fixture.0.join("stable/Songs/42 Artist - Fixture").exists());
}
