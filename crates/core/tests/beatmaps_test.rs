use lazer2stable_core::beatmaps::{
    assemble_local_osz, copy_to_songs, extract_to_songs, installed_in_stable, InstalledBeatmaps,
};
use lazer2stable_core::models::{BeatmapSetDump, NamedFile};
use std::fs::{self, File};
use std::io::Write;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

#[test]
fn test_installed_in_stable_scanner() {
    let temp = tempfile::tempdir().unwrap();
    let songs_dir = temp.path().join("Songs");
    fs::create_dir_all(&songs_dir).unwrap();

    fs::create_dir(songs_dir.join("12345 Kurokotei - Galaxy Collapse")).unwrap();
    fs::create_dir(songs_dir.join("67890")).unwrap();
    fs::create_dir(songs_dir.join("not_an_id_folder")).unwrap();
    // Must not falsely parse non-beatmap folders starting with digits
    fs::create_dir(songs_dir.join("2024_pack")).unwrap();
    fs::create_dir(songs_dir.join("727pp_collection")).unwrap();

    let installed = installed_in_stable(&songs_dir);
    assert!(installed.contains(&12345));
    assert!(installed.contains(&67890));
    assert!(!installed.contains(&2024));
    assert!(!installed.contains(&727));
    assert_eq!(installed.len(), 2);

    // Local/unsubmitted folder matching by target_folder_name
    fs::create_dir(songs_dir.join("My Artist - Local Map")).unwrap();
    let full = InstalledBeatmaps::scan(&songs_dir);
    let local_set = BeatmapSetDump {
        id: "uuid-1".to_string(),
        online_id: -1,
        title: "Local Map".to_string(),
        artist: "My Artist".to_string(),
        files: vec![],
    };
    assert!(full.contains(&local_set));
}

#[test]
fn test_copy_to_songs_direct_and_no_video() {
    let temp = tempfile::tempdir().unwrap();
    let files_dir = temp.path().join("files");
    let songs_dir = temp.path().join("Songs");

    let osu_hash = "aaaaaaaaaaaaaaaa";
    let sb_hash = "cccccccccccccccc";
    let vid_hash = "bbbbbbbbbbbbbbbb";
    fs::create_dir_all(files_dir.join("a/aa")).unwrap();
    fs::create_dir_all(files_dir.join("b/bb")).unwrap();
    fs::create_dir_all(files_dir.join("c/cc")).unwrap();
    fs::write(
        files_dir.join("a/aa").join(osu_hash),
        b"osu file format v14",
    )
    .unwrap();
    fs::write(files_dir.join("c/cc").join(sb_hash), b"sprite").unwrap();
    fs::write(files_dir.join("b/bb").join(vid_hash), b"fake mp4").unwrap();

    let set = BeatmapSetDump {
        id: "set-uuid".to_string(),
        online_id: 777,
        title: "Test".to_string(),
        artist: "Artist".to_string(),
        files: vec![
            NamedFile {
                filename: "diff.osu".to_string(),
                hash: osu_hash.to_string(),
            },
            NamedFile {
                filename: "sb/bg.png".to_string(),
                hash: sb_hash.to_string(),
            },
            NamedFile {
                filename: "video.mp4".to_string(),
                hash: vid_hash.to_string(),
            },
        ],
    };

    let folder = set.target_folder_name();
    assert_eq!(folder, "777 Artist - Test");

    let dest = copy_to_songs(&set, &files_dir, &songs_dir, &folder, true).expect("copy failed");
    assert_eq!(
        fs::read_to_string(dest.join("diff.osu")).unwrap(),
        "osu file format v14"
    );
    assert_eq!(fs::read(dest.join("sb/bg.png")).unwrap(), b"sprite");
    assert!(!dest.join("video.mp4").exists());
}

#[test]
fn test_copy_to_songs_missing_file_leaves_no_partial_folder() {
    let temp = tempfile::tempdir().unwrap();
    let files_dir = temp.path().join("files");
    let songs_dir = temp.path().join("Songs");
    fs::create_dir_all(&files_dir).unwrap();

    let set = BeatmapSetDump {
        id: "missing-uuid".to_string(),
        online_id: 888,
        title: "Broken".to_string(),
        artist: "Artist".to_string(),
        files: vec![NamedFile {
            filename: "diff.osu".to_string(),
            hash: "1111111111111111".to_string(),
        }],
    };

    assert!(copy_to_songs(&set, &files_dir, &songs_dir, "888 Artist - Broken", false).is_err());
    assert!(!songs_dir.join("888 Artist - Broken").exists());
}

#[test]
fn test_extract_to_songs() {
    let temp = tempfile::tempdir().unwrap();
    let songs_dir = temp.path().join("Songs");
    let osz_path = temp.path().join("12345.osz");

    // Create a mock .osz
    let file = File::create(&osz_path).unwrap();
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default();
    zip.start_file("song.osu", options).unwrap();
    zip.write_all(b"osu file format v14").unwrap();
    zip.finish().unwrap();

    extract_to_songs(&osz_path, &songs_dir, 12345).expect("extraction failed");

    let target_folder = songs_dir.join("12345");
    assert!(target_folder.exists());
    assert_eq!(
        fs::read_to_string(target_folder.join("song.osu")).unwrap(),
        "osu file format v14"
    );
}

#[test]
fn test_extract_corrupt_osz_does_not_leave_empty_song_folder() {
    let temp = tempfile::tempdir().unwrap();
    let songs_dir = temp.path().join("Songs");
    let corrupt_osz = temp.path().join("99999.osz");
    fs::write(&corrupt_osz, b"<html>502 Bad Gateway</html>".repeat(100)).unwrap();

    assert!(extract_to_songs(&corrupt_osz, &songs_dir, 99999).is_err());
    assert!(
        !songs_dir.join("99999").exists(),
        "corrupt archive must not leave an empty Songs/<id> directory behind"
    );
}

#[test]
fn test_assemble_local_osz_respects_no_video() {
    let temp = tempfile::tempdir().unwrap();
    let files_dir = temp.path().join("files");
    let cache_dir = temp.path().join("cache");

    let osu_hash = "aaaaaaaaaaaaaaaa";
    let vid_hash = "bbbbbbbbbbbbbbbb";
    fs::create_dir_all(files_dir.join("a/aa")).unwrap();
    fs::create_dir_all(files_dir.join("b/bb")).unwrap();
    fs::write(
        files_dir.join("a/aa").join(osu_hash),
        b"osu file format v14",
    )
    .unwrap();
    fs::write(files_dir.join("b/bb").join(vid_hash), b"fake mp4 bytes").unwrap();

    let set = BeatmapSetDump {
        id: "uuid-777".to_string(),
        online_id: 777,
        title: "Test".to_string(),
        artist: "Artist".to_string(),
        files: vec![
            NamedFile {
                filename: "diff.osu".to_string(),
                hash: osu_hash.to_string(),
            },
            NamedFile {
                filename: "video.mp4".to_string(),
                hash: vid_hash.to_string(),
            },
        ],
    };

    let osz = assemble_local_osz(&set, &files_dir, &cache_dir, "777 Artist - Test", true)
        .expect("local assembly");
    let archive = zip::ZipArchive::new(File::open(&osz).unwrap()).unwrap();
    assert_eq!(archive.len(), 1);
    let names: Vec<String> = archive
        .file_names()
        .map(|n| n.unwrap().into_owned())
        .collect();
    assert_eq!(names, vec!["diff.osu".to_string()]);
}
