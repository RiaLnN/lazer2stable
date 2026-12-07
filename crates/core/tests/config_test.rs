use lazer2stable_core::config::Config;
use std::path::PathBuf;

#[test]
fn test_default_config_serialization() {
    let config = Config::default();
    let toml_str = toml::to_string(&config).expect("failed to serialize");
    let deserialized: Config = toml::from_str(&toml_str).expect("failed to deserialize");
    assert_eq!(
        config.beatmaps.delivery_mode,
        deserialized.beatmaps.delivery_mode
    );
    assert_eq!(config.beatmaps.delivery_mode, "extract");
    assert!(config.beatmaps.enabled);
    assert!(config.skins.enabled);
}

#[test]
fn test_config_save_and_load() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let config_path = temp_dir.path().join("config.toml");

    let mut config = Config::default();
    config.beatmaps.no_video = true;
    config.save(&config_path).expect("failed to save config");

    let loaded = Config::load_or_default(&config_path).expect("failed to load config");
    assert!(loaded.beatmaps.no_video);
}

#[test]
fn test_partial_and_legacy_toml_deserialization() {
    // Legacy v0.2 configs containing source_mode/concurrency/sources must still load cleanly.
    let legacy = r#"
[beatmaps]
no_video = true
source_mode = "network"
concurrency = 8
sources = ["catboy", "nerinyan"]
"#;
    let config: Config = toml::from_str(legacy).expect("legacy/partial config should deserialize");
    assert!(config.beatmaps.no_video);
    assert!(config.beatmaps.enabled);
    assert_eq!(config.beatmaps.delivery_mode, "extract");
    assert_eq!(config.paths.cache_dir, PathBuf::from("cache"));

    let partial_paths = r#"
[paths]
lazer_dir = "/custom/lazer"
"#;
    let config2: Config =
        toml::from_str(partial_paths).expect("partial paths section should deserialize");
    assert_eq!(
        config2.paths.lazer_dir,
        Some(PathBuf::from("/custom/lazer"))
    );
    assert_eq!(config2.paths.cache_dir, PathBuf::from("cache"));
}

#[test]
fn test_load_without_saving_does_not_create_file() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let config_path = temp_dir.path().join("dry_run_config.toml");
    assert!(!config_path.exists());

    let _cfg = Config::load_without_saving(&config_path).expect("should load defaults");
    assert!(
        !config_path.exists(),
        "load_without_saving must not create a file on disk"
    );
}

#[test]
fn test_resolve_lazer_dir_from_realm_path() {
    let mut cfg = Config::default();
    cfg.paths.lazer_dir = None;
    cfg.paths.realm_path = Some(PathBuf::from("/tmp/custom-osu/client.realm"));

    let (lazer_dir, realm_path) = cfg.paths.resolve_lazer_paths();
    assert_eq!(lazer_dir, Some(PathBuf::from("/tmp/custom-osu")));
    assert_eq!(
        realm_path,
        Some(PathBuf::from("/tmp/custom-osu/client.realm"))
    );
}

#[test]
fn test_detector_lazer_dir() {
    // CI runners do not have osu!lazer installed; validate default_realm_path only if detected.
    if let Some(lazer_dir) = lazer2stable_core::detector::detect_lazer_dir() {
        let realm = lazer2stable_core::detector::default_realm_path(&lazer_dir);
        assert_eq!(realm, lazer_dir.join("client.realm"));
    }
}
