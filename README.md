<p align="center"><img src="src-tauri/icons/128x128@2x.png" width="128" alt="Riddle RAR icon"></p>

<h1 align="center">Riddle RAR</h1>

<p align="center">A free, open-source archive manager for Windows. Fast, themeable and simple to use.<br>
Made by <a href="https://riddlecoding.com">Riddle Coding</a>.</p>

<p align="center"><a href="https://ko-fi.com/dantheman7777"><img src="https://img.shields.io/badge/Support%20on-Ko--fi-FF5E5B?logo=ko-fi&amp;logoColor=white" alt="Support on Ko-fi"></a></p>

![Riddle RAR, dark theme](docs/screenshots/dark.png)

## What it does

- **Opens almost anything:** RAR, 7z, ZIP, TAR, TAR.GZ/XZ/BZ2/ZST, ISO, CAB, WIM, ARJ, LZH and 40+ more.
- **Creates** 7z, ZIP, TAR, TAR.ZST, TAR.XZ and TAR.GZ archives with simple presets: Fast, Smart, Smallest.
- **Browse like a folder**, with a folder tree, breadcrumbs, sortable columns and real folder sizes.
- **Instant search** across the whole archive.
- **Double-click a file** to open it with its normal app. Archives inside archives open right in Riddle RAR.
- **Drag and drop:** drop an archive to open it, drop files to compress them or add them to the open archive, and drag files out to Explorer.
- **Smart extract:** an archive with one main folder is extracted without a doubled `name\name\` folder.
- **Background jobs** with progress, time left and cancel. The window never freezes.
- **Passwords:** AES-256 for 7z and ZIP, optional hidden file names, password strength meter.
- **Add, delete and test** files in 7z, ZIP and TAR archives.
- **Split archives** into parts (25 MB, 100 MB, 700 MB, 2 GB, 4 GB).
- **Themes:** Dark, Light, Riddle Gold, Midnight Blue, Follow Windows, plus your own.
- No nag screens, no ads, no telemetry.

### New in 2.3.3

A safety release:

- **Your other archives are never touched:** cancelling a new `photos.7z` no longer deletes an older split
  `photos.7z.001`, `.002`… next to it.
- **TAR.GZ, TAR.XZ and TAR.ZST:** a file that changes while it is being packed no longer breaks the archive,
  Cancel works at once in the middle of a big file, and links are packed and extracted as copies of what
  they point to. Anything that couldn't be included is named in a warning.
- **Adding to a locked archive asks for its password** instead of putting the new files in unprotected.
- **Saved passwords:** a portable copy used on a second PC keeps a list per PC instead of replacing the first one.
- **Files from downloaded archives keep Windows' "from the internet" mark**, so SmartScreen and Office still
  check them.
- **Thousands of files at once:** extract, delete, add and rename work for any number of selected files.
- **Closing the window** asks first while jobs are running.
- **7-Zip 26.07**, with the security fixes since 26.01.
- **Passwords with a `"`** now work on Windows exactly as typed. If an archive made with an older version doesn't
  open, try `\` in place of each `"`: that is what older versions passed on.

### New in 2.3.2

- **No silent gaps:** every new archive is checked against the files you picked. If a file is locked or a
  folder can't be opened, the job stops and names them, instead of finishing without them.
- **Replacing an archive is safe:** the new archive is built beside the old one and only takes its
  place when it is complete, so cancelling or a failure never costs you the old archive.

### New in 2.3.1

- A file that is deleted or moved while an archive is being made (for example a download that
  finishes) no longer throws the whole archive away: the archive is kept and the warning names the file.
  A file that can't be read still stops the job, and the message now says which file it is.
- Small sizes in warnings show in MB or KB instead of "0.00 GB"; pop-ups no longer cover the job list.

### New in 2.3

- **New icon:** the Riddle Coding logo is now the main mark, with a small archive box in the corner.
- **Knows what won't shrink:** large files are sampled, so game data, encrypted files and other
  already-compressed files are stored at once, whatever their name. This now also works for split
  archives, self-extracting archives and "Add to archive".
- **Incomplete archives are reported everywhere:** extract, test, convert and batch jobs tell you when
  an archive is cut off or damaged, not only when you open it.
- **Speed in the jobs panel**, next to the time left.
- **Leaves memory for other programs:** 7z compression uses at most about half of the free memory.
- **Smart** is the new name of the recommended compression level (it was called Balanced).
- **Free space check:** creating or extracting stops before it starts if the files can't fit, and the
  create dialog shows the size to pack and the free space on the target drive.
- **No leftovers:** a cancelled or failed archive (including split parts) is deleted.
- **Big backup profile:** multi-core tar.zst for very large folders.

### New in 2.2.2

- **Sharper app icon:** drawn from the Riddle Coding vector logo at every size.

### New in 2.2.1

- **Faster on videos and photos:** when you make a 7z or ZIP, files that are already compressed
  (videos, photos, music, other archives) are stored as they are and only the rest is compressed.
  In testing, recompressing 5 GB of videos took 5 minutes to save less than 1%; they now go in at
  Store speed.
- **Warnings for incomplete archives:** if an archive is cut short or only part of it can be read
  (for example an unfinished download), Riddle RAR now says so when you open it instead of quietly
  showing only the readable part.

### New in 2.2

- **Saved passwords:** tick *Remember this password* when you unlock an archive. Next time a locked
  archive opens, Riddle RAR quietly tries your saved passwords first and only asks if none fit.
  On Windows the list is encrypted with your Windows account (DPAPI) and never leaves the PC.
  Manage it in Settings > Manage saved passwords.
- **Compression profiles:** pick a ready-made set in the Create dialog, such as *Email attachment
  (ZIP, 25 MB parts)*, *Backup (7z, smallest)* or *Private (7z, password, hidden names)*, or save your own.
- **Batch extract and test:** Tools > *Extract many archives…* and *Test many archives…* handle a whole
  pile at once (next to each archive or all into one folder) and end with one summary. Selecting several
  archives in Explorer and choosing *Extract here* does the same. Parts 2, 3… of split archives are skipped.
- **Portable version:** `Riddle-RAR_x.y.z_x64_portable.zip` runs from any folder or USB stick. Settings and
  saved passwords stay in a `data` folder next to it, and nothing is written to the PC.
- The app is now called **Riddle RAR** (without the dash). Updating removes the old "Riddle-RAR"
  install and shortcuts; your settings are kept.

### New in 2.0

![Preview pane and recovery data](docs/screenshots/preview.png)

- **Explorer right-click menu:** right-click files or folders for *Add to archive…*, *Compress to ZIP*,
  *Compress to 7z* and *Scan with Microsoft Defender*; right-click an archive for *Extract here (smart)*,
  *Extract to its own folder* and *Extract files…*. Select many files and they go into one archive.
  On Windows 11 the menu is under *Show more options*. Turn it off in Settings.
- **Virus scan** with the Microsoft Defender already in Windows (Tools > Scan for viruses). Nothing is
  deleted or moved; you see what Defender found.
- **Protect and repair:** Tools > Protect saves Reed-Solomon recovery data next to the archive
  (`archive.7z.rrec`, 1-20% of its size). If the archive gets damaged, Tools > Check and repair rebuilds
  it from that data, then checks the result against the original SHA-256.
- **Self-extracting archives (SFX):** make a 7z that unpacks itself as an `.exe`, from the Create dialog
  or Tools > Make self-extracting.
- **Preview pane (F3):** see images and text files without extracting them, plus size, CRC and dates.
- **More tools:** rename files and folders inside an archive (F2), convert between formats (RAR to 7z or ZIP too),
  archive info and comments (Ctrl+I), CRC32 and SHA-256 checksums, and a compression benchmark.

| Riddle Gold | Light | Midnight Blue |
| --- | --- | --- |
| ![Riddle Gold](docs/screenshots/riddle-gold.png) | ![Light](docs/screenshots/light.png) | ![Midnight Blue](docs/screenshots/midnight.png) |

## Install

Download the latest `Riddle-RAR_x.y.z_x64-setup.exe` (or the `.msi`) from
[Releases](https://github.com/DanRiddle/Riddle-RAR/releases) and run it. No admin rights needed.

**Portable:** download `Riddle-RAR_x.y.z_x64_portable.zip`, unzip it anywhere and run `Riddle RAR.exe`.
The `portable.txt` file next to it is what makes it portable; delete it to use the normal settings folder.
The portable copy tells you when a new version is out but doesn't replace itself.

From 2.1 on, Riddle RAR updates itself: when it starts it checks GitHub for a newer release,
downloads it and installs it (if you're busy, it asks first with a *Restart and update* button).
Updates are signed, and the app only installs files signed with the Riddle RAR key. You can turn
this off in Settings, or check by hand in About > Check for updates.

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
| F2 | Rename the selected file or folder |
| F3 | Show or hide the preview pane |
| Ctrl+I | Archive info |

## Make your own theme

Open **Settings** and click **Open themes folder**. Copy `sample-theme.css`, give it a new
file name, change the colours, and reopen Settings to pick it. The first line
`/* name: My Theme */` sets the name shown in the app. The selector must be
`:root[data-theme="custom:<file name without .css>"]`.

## How it works

Riddle RAR is a [Tauri 2](https://tauri.app) app: a Rust core with a TypeScript UI.

- `src-tauri/src/engine/` is the archive engine. `sevenzip.rs` drives the bundled
  [7-Zip](https://github.com/ip7z/7zip) command-line engine for most formats.
  `tarball.rs` reads and writes compressed TAR files natively (multi-threaded xz and zstd)
  so you see the real file list instead of a nested `.tar`.
- `src-tauri/src/jobs.rs` runs every long task on its own thread and streams progress to the UI.
- `src-tauri/src/engine/recovery.rs` makes and uses the `.rrec` recovery files (Reed-Solomon over
  interleaved blocks, with a hash per block to find the damage).
- `src-tauri/src/engine/defender.rs` runs Windows Defender's `MpCmdRun.exe`; `src-tauri/src/shell.rs`
  writes the Explorer menu under `HKEY_CURRENT_USER` (no admin rights).
- `src/` is the UI: `browser.ts` (virtualised file list and tree), `dialogs.ts`, `tools.ts`, `jobs.ts`, `themes.ts`.

Riddle RAR is built from scratch. It does not contain or reverse engineer any WinRAR code,
and it cannot create `.rar` files (only RARLAB may). It opens them through 7-Zip. Its recovery
data is its own format (`.rrec`), not WinRAR's recovery record.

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

Releases are built by GitHub Actions: push a tag like `v2.1.0` and the workflow attaches the
installers and `latest.json` (the update manifest) to a GitHub release. Release builds are signed
for the updater with the `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
repository secrets; a tag build fails if they are missing. Bump the version in `package.json`,
`src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json` before tagging.

## License

MIT, see [LICENSE](LICENSE). The bundled 7-Zip engine has its own license, see
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

## Support

Riddle RAR is free, with no ads or nag screens. If it helps you, you can
[buy me a coffee on Ko-fi](https://ko-fi.com/dantheman7777), and visit
[riddlecoding.com](https://riddlecoding.com) for my other projects.
