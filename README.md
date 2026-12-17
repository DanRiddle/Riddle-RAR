<p align="center"><img src="src-tauri/icons/128x128@2x.png" width="128" alt="Riddle-RAR icon"></p>

<h1 align="center">Riddle-RAR</h1>

<p align="center">A free, open-source archive manager for Windows. Fast, themeable and simple to use.<br>
Made by <a href="https://riddlecoding.com">Riddle Coding</a>.</p>

![Riddle-RAR, dark theme](docs/screenshots/dark.png)

## What it does

- **Opens almost anything:** RAR, 7z, ZIP, TAR, TAR.GZ/XZ/BZ2/ZST, ISO, CAB, WIM, ARJ, LZH and 40+ more.
- **Creates** 7z, ZIP, TAR, TAR.ZST, TAR.XZ and TAR.GZ archives with simple presets: Fast, Balanced, Smallest.
- **Browse like a folder**, with a folder tree, breadcrumbs, sortable columns and real folder sizes.
- **Instant search** across the whole archive.
- **Double-click a file** to open it with its normal app. Archives inside archives open right in Riddle-RAR.
- **Drag and drop:** drop an archive to open it, drop files to compress them or add them to the open archive, and drag files out to Explorer.
- **Smart extract:** an archive with one main folder is extracted without a doubled `name\name\` folder.
- **Background jobs** with progress, time left and cancel. The window never freezes.
- **Passwords:** AES-256 for 7z and ZIP, optional hidden file names, password strength meter.
- **Add, delete and test** files in 7z, ZIP and TAR archives.
- **Split archives** into parts (100 MB, 700 MB, 2 GB, 4 GB).
- **Themes:** Dark, Light, Riddle Gold, Midnight Blue, Follow Windows, plus your own.
- No nag screens, no ads, no telemetry.

| Riddle Gold | Light | Midnight Blue |
| --- | --- | --- |
| ![Riddle Gold](docs/screenshots/riddle-gold.png) | ![Light](docs/screenshots/light.png) | ![Midnight Blue](docs/screenshots/midnight.png) |

## Install

Download the latest `Riddle-RAR_x.y.z_x64-setup.exe` (or the `.msi`) from
[Releases](https://github.com/DanRiddle/Riddle-RAR/releases) and run it. No admin rights needed.

## Keyboard shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+O | Open an archive |
| Ctrl+N | Create a new archive |
| Ctrl+E | Extract |
| Ctrl+F | Search in the archive |
| Enter / double-click | Open a folder or file |
| Backspace / Alt+Up | Up one folder |
| Delete | Delete selected files from the archive |
| Ctrl+A | Select all |
| F5 | Reload the archive |
| Ctrl+W | Close the archive |

## Make your own theme

Open **Settings** and click **Open themes folder**. Copy `sample-theme.css`, give it a new
file name, change the colours, and reopen Settings to pick it. The first line
`/* name: My Theme */` sets the name shown in the app. The selector must be
`:root[data-theme="custom:<file name without .css>"]`.

## How it works

Riddle-RAR is a [Tauri 2](https://tauri.app) app: a Rust core with a TypeScript UI.

- `src-tauri/src/engine/` is the archive engine. `sevenzip.rs` drives the bundled
  [7-Zip](https://github.com/ip7z/7zip) command-line engine for most formats.
  `tarball.rs` reads and writes compressed TAR files natively (multi-threaded xz and zstd)
  so you see the real file list instead of a nested `.tar`.
- `src-tauri/src/jobs.rs` runs every long task on its own thread and streams progress to the UI.
- `src/` is the UI: `browser.ts` (virtualised file list and tree), `dialogs.ts`, `jobs.ts`, `themes.ts`.

Riddle-RAR is built from scratch. It does not contain or reverse engineer any WinRAR code,
and it cannot create `.rar` files (only RARLAB may). It opens them through 7-Zip.

## Build from source

Requirements: [Node.js 22](https://nodejs.org), [Rust](https://rustup.rs), and on Windows the
"Desktop development with C++" workload of Visual Studio Build Tools.

```bash
npm install
npm run fetch-7zip        # downloads the pinned 7-Zip engine into src-tauri/bin (SHA-256 checked)
npm run tauri dev         # run with live reload
npm run tauri build       # build the installer into src-tauri/target/release/bundle
cd src-tauri && cargo test   # engine tests, including real 7-Zip round trips
```

Releases are built by GitHub Actions: push a tag like `v1.0.0` and the workflow attaches the
installer to a GitHub release.

## License

MIT, see [LICENSE](LICENSE). The bundled 7-Zip engine has its own license, see
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

If Riddle-RAR helps you, visit [riddlecoding.com](https://riddlecoding.com).
