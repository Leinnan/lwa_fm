# lwa_fm

[![build](https://github.com/Leinnan/lwa_fm/actions/workflows/rust.yml/badge.svg)](https://github.com/Leinnan/lwa_fm/actions/workflows/rust.yml) [![license](https://img.shields.io/github/license/Leinnan/lwa_fm)](LICENSE)

A (free) File Manager built with egui in Rust. Just a hobby, won't be big and ~~slow~~ professional like Finder or Windows Explorer.

![DirFleet screenshot](image.png)

## Download

Installers are on the [Releases](https://github.com/Leinnan/lwa_fm/releases) page. The builds aren't signed with a publisher certificate, so each system asks for confirmation the first time:

- **Windows** (`.msi`): SmartScreen shows a warning; choose "More info", then "Run anyway".
- **macOS** (`.pkg`, Apple Silicon): the builds aren't notarized. After the first blocked attempt, choose "Open Anyway" in System Settings → Privacy & Security. Folder and Full Disk Access may have to be granted again after an update.
- **Linux** (`.AppImage`, x86_64): run `chmod +x` on the file first. It needs GTK 3 installed on the system.

## Build the native macOS app

The SwiftUI app runs on Apple Silicon with macOS 14 or later. Install Xcode,
select it as the active developer directory, install Rust via rustup, and run
`brew install just xcodegen jq` and `rustup target add aarch64-apple-darwin`.

- `just apple-doctor` checks prerequisites. The build installs its pinned BoltFFI
  CLI locally on first use. Run `just apple-tools` to install it ahead of time.
- `just apple-package` builds and copies the app to `DirFleetNative.app` in the
  repository root. Open it with `open DirFleetNative.app`.
- `just apple-build` builds into `apple/build/Build/Products/Release/DirFleet.app`.
  `just apple-run` builds and opens that copy.
- `just apple-test` runs the native tests, including the local SFTP tests.
  `just apple-uitest` runs the UI tests with macOS UI automation permission.
- `just apple-clean` removes the generated project, build products, and
  `DirFleetNative.app`.

## Configuration

There is no config file to edit by hand. Change settings in the app's Settings dialog, which has these pages: General, Appearance, Files & folders, Previews, Keyboard and Plugins. Each page except Keyboard and Plugins has a "Restore defaults" button.

Settings are saved automatically to `app.ron`. Settings missing from the file use their defaults.

### Command line and environment

| Name | Purpose |
| --- | --- |
| `--present-mode <mode>` or `LWA_FM_PRESENT_MODE` | The wgpu present mode: `fifo`, `mailbox`, `immediate` or `auto-no-vsync`. Any other value uses auto vsync, which is also the default. The flag takes priority over the variable. |
| `DIRFLEET_PLUGINS_DIR` | Use another plugins folder. See [docs/plugins.md](docs/plugins.md) for how plugins work. |

### File locations

Every folder is named after the app id, `io.github.leinnan.dirfleet`, shown below as `<id>`.

| What | Linux | macOS | Windows |
| --- | --- | --- | --- |
| Settings | `~/.local/share/<id>/app.ron` | `~/Library/Application Support/<id>/app.ron` | `%APPDATA%\<id>\data\app.ron` |
| Plugins | `~/.config/<id>/plugins` | `~/Library/Application Support/<id>/plugins` | `%APPDATA%\<id>\config\plugins` |
| Plugin data | `~/.local/share/<id>/plugin-data` | `~/Library/Application Support/<id>/plugin-data` | `%APPDATA%\<id>\data\plugin-data` |
| Downloaded FFmpeg | `~/.local/share/<id>/ffmpeg` | `~/Library/Application Support/<id>/ffmpeg` | `%LOCALAPPDATA%\<id>\data\ffmpeg` |
| Thumbnail cache | `~/.cache/<id>/thumbnails` | `~/Library/Caches/<id>/thumbnails` | `%LOCALAPPDATA%\<id>\cache\thumbnails` |
| Directory cache, open history and chosen thumbnails | `~/.local/share/<id>/dirs` | `~/Library/Application Support/<id>/dirs` | `%APPDATA%\<id>\data\dirs` |

Files in the folders older versions used are moved here at startup.

On Linux, `XDG_DATA_HOME`, `XDG_CONFIG_HOME` and `XDG_CACHE_HOME` replace `~/.local/share`, `~/.config` and `~/.cache` when set.

## Contributing

Please feel free to open a PR!

When I doubt what can be contributed take a look on GitHub Issues.

Please keep PRs (reasonably) small and scoped.

## Contributors

<p align="center">
<a href="https://github.com/Leinnan/lwa_fm/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=Leinnan/lwa_fm"/>
</a>
</p>

Development requires Rust 1.95 or newer. Windows uses Fluent styling with the system accent (read at startup), Segoe UI and Cascadia Mono when available, and native rounded window/caption styling. The saved System/Light/Dark appearance setting is preserved; light/dark changes apply live.
