<div align="center">

<p align="center">
  <a href="https://github.com/RiaLnN/lazer2stable/releases/latest">
    <img alt="lazer2stable" src="docs/logo-text.png" height="84">
  </a>
</p>

**Move your beatmaps and custom skins from osu!lazer to osu!stable in a few clicks — 100% offline.**

[![Latest release](https://img.shields.io/github/v/release/RiaLnN/lazer2stable?style=flat-square)](https://github.com/RiaLnN/lazer2stable/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/RiaLnN/lazer2stable/total?style=flat-square)](https://github.com/RiaLnN/lazer2stable/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)
![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey?style=flat-square)

<img src="docs/screenshot-gui.png" alt="lazer2stable GUI" width="800">

</div>

---

## What does it do?

If you play on osu!lazer and want your stuff in osu!stable, lazer2stable copies everything directly from lazer's local storage — no internet or beatmap mirrors required:

- **Beatmaps**: every beatmap set from your lazer library (including local, unsubmitted, and graveyard maps) is copied straight into stable's `Songs` folder, preserving original files and MD5 hashes for Ranked/Loved leaderboards.
- **Skins**: every custom skin is rebuilt from lazer's storage and installed into stable's `Skins` folder (also exported as `.osk` files).

Your lazer data is **never modified**. The tool only reads from it.

---

## Download

1. Open the [**Releases page**](https://github.com/RiaLnN/lazer2stable/releases/latest).
2. Download the archive for your system:

| Platform | Archive | Launch from the extracted folder |
| --- | --- | --- |
| Windows (64-bit) | `lazer2stable-vX.Y.Z-windows-x64.zip` | `lazer2stable-gui.exe` |
| Linux (64-bit) | `lazer2stable-vX.Y.Z-linux-x64.tar.gz` | `./lazer2stable-gui` |

3. Extract the **entire** archive to a folder. **Keep all files together**, especially `bridge/`: it reads the osu!lazer database. Each archive also bundles the application icon (`lazer2stable.ico` on Windows; `lazer2stable.png` and `lazer2stable.svg` on Linux). The release includes the bridge runtime, so you don't need to install .NET or Rust.

On Linux, open a terminal in the extracted folder and run `./lazer2stable-gui`. If the window doesn't open, see [Linux GUI troubleshooting](#faq-and-troubleshooting).

> **Windows note:** SmartScreen may warn about an unrecognized app because the executable is not code-signed. Click **More info → Run anyway** if you downloaded it from this repository's Releases page.

---

## Quick start (GUI)

1. **Close osu!lazer.** This makes sure its database is not locked.
2. Run `lazer2stable-gui` (`lazer2stable-gui.exe` on Windows).
3. On the **Beatmaps** tab, choose how to deliver your maps (see [Delivery options](#delivery-options)).
4. On the **Skins** tab, tick the skins you want, or use *Select All*.
5. Check the **Settings** tab. Folders are detected automatically, change them only if something looks wrong.
6. Press **Start Migration** and wait for the progress bar to finish.
7. Start (or restart) osu!stable. Your maps and skins are there.

Need details? Open the log viewer at the bottom of the window.

---

## Delivery options

| I want to... | Use |
| --- | --- |
| Copy maps straight into `Songs/` (fastest, no zip overhead) | Delivery **extract** (default) |
| Build `.osz` archives and let osu!stable import them itself | Delivery **open** |
| Save disk space | Enable **no video** |

Maps already present in stable are skipped automatically, so you can safely run the tool again.

---

## FAQ and troubleshooting

**Is it safe? Will it break my lazer or stable?**
lazer's `client.realm` is opened strictly read-only. Files are copied with path-traversal (Zip Slip) protection via atomic staging folders. Maps already in stable are skipped, not overwritten.

**Does it need an internet connection?**
No. All beatmaps and skins are read directly from your local osu!lazer `files/` store — no mirrors, no rate limits, and unsubmitted/local maps transfer too.

**The tool cannot find my osu! folders.**
Open the **Settings** tab (or pass `--lazer-dir`, `--stable-dir` in the CLI) and select them manually. On Windows the defaults are usually `%AppData%\osu` (lazer) and `%LocalAppData%\osu!` (stable).

**It says the database is locked or fails to read it.**
Close osu!lazer completely, including the system tray, and try again.

**My new maps are not showing in stable.**
Restart osu!stable (or press `F5` on song select) so it rescans the `Songs` folder.

**The Linux GUI does not start.**
Make sure GTK 3 and the usual X11/Wayland libraries are installed (for example `libgtk-3-0` on Debian/Ubuntu).

**Does it work on macOS?**
Not at the moment. Releases are provided for Windows and Linux.

---

## Command-line usage

Prefer a terminal? Everything the GUI does is available in the CLI:

```bash
# Preview what would be migrated, changes nothing
lazer2stable-cli --dry-run

# Run the full migration with auto-detected folders
lazer2stable-cli

# Skins only
lazer2stable-cli --skins-only

# First 20 beatmaps, without videos
lazer2stable-cli --limit 20 --no-video

# Custom folders
lazer2stable-cli \
  --realm "C:\Users\<user>\AppData\Roaming\osu\client.realm" \
  --stable-dir "C:\Users\<user>\AppData\Local\osu!"
```

<details>
<summary><b>All CLI options</b></summary>

```text
Options:
  -c, --config <CONFIG>            Path to config file [default: config.toml]
      --realm <REALM>              Path to osu!lazer client.realm database file
      --lazer-dir <LAZER_DIR>      Path to osu!lazer root directory (containing files/ and client.realm)
      --stable-dir <STABLE_DIR>    Path to osu!stable directory
      --songs-dir <SONGS_DIR>      Path to osu!stable Songs folder
      --skins-dir <SKINS_DIR>      Path to osu!stable Skins folder
      --mode <MODE>                Delivery mode for beatmaps: "extract" or "open"
      --no-video                   Exclude video tracks to save disk space
      --no-skip-installed          Do not skip beatmaps already found in stable Songs/
      --skins-only                 Migrate only custom skins
      --beatmaps-only              Migrate only beatmap sets
      --limit <LIMIT>              Limit the number of beatmaps to process
      --dry-run                    Inspect found items without making changes
  -h, --help                       Print help
  -V, --version                    Print version
```

</details>

---

## Configuration

Copy `config.example.toml` to `config.toml` (next to the executable) to change defaults:

```toml
[paths]
cache_dir = "cache"

[beatmaps]
enabled = true
delivery_mode = "extract"     # "extract" (direct copy) or "open" (build .osz & launch)
no_video = false
skip_existing = true

[skins]
enabled = true
export_as_osk = true
unpack_to_stable = true
```

CLI flags always override values from the config file.

---

## For developers

<details>
<summary><b>How it works</b></summary>

```
client.realm ──(realm-bridge, C#)──> metadata ──(Rust core)──┬──> Songs/ or .osz (beatmaps)
                                                               └──> Skins/ & .osk (skins)
```

A small C# bridge reads lazer's Realm database and dumps metadata as JSON. The Rust core then copies beatmap files directly from lazer's content-addressed `files/` storage into stable's `Songs/` folder (or builds `.osz` packages in `open` mode) and rebuilds custom skins.

```
lazer_to_stable/
├── bridge/                     # C# dynamic Realm bridge (.NET 8, Realm 20.1.0)
├── crates/
│   ├── core/                   # shared library (bridge, config, detector, beatmaps, skins)
│   ├── cli/                    # command-line executable
│   └── gui/                    # egui desktop application (with embedded app icon)
├── docs/                       # app icons (logo.svg, logo-*.png, logo-text.png, lazer2stable.ico) & screenshots
├── packaging/                  # files bundled into release archives
├── config.example.toml
└── README.md
```

</details>

<details>
<summary><b>Building from source</b></summary>

Requirements: [Rust](https://rustup.rs/) (1.80+ or latest stable) and [.NET SDK 8.0+](https://dotnet.microsoft.com/download).

```bash
# 1. Build the Realm bridge
dotnet build bridge/BeatmapDump.csproj -c Release

# 2. Build the Rust workspace (CLI and GUI)
cargo build --release
```

Outputs:

- `target/release/lazer2stable-gui`
- `target/release/lazer2stable-cli`
- `bridge/bin/Release/net8.0/realm-bridge.dll`

Run directly from source:

```bash
cargo run --release -p lazer2stable-gui
cargo run --release -p lazer2stable-cli -- --dry-run
```

On Linux you also need the GUI development packages: `libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgtk-3-dev`.

</details>

Releases are built automatically by GitHub Actions when a `v*` tag is pushed.

---

## Contributing

Bug reports and pull requests are welcome. When reporting a problem, please include your OS, the app version, and the log from the GUI's log viewer (or the CLI output).

---

## License

[MIT](LICENSE)
