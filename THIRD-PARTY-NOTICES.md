# Third-party notices

Riddle-RAR's own code is MIT licensed (see `LICENSE`). The Windows installer
also ships the following unmodified third-party software.

## 7-Zip

- Files: `bin/7z.exe`, `bin/7z.dll`, `bin/7z.sfx` (the self-extractor module), `bin/License.txt`
- Author: Igor Pavlov, https://www.7-zip.org
- Source and releases: https://github.com/ip7z/7zip
- Version: 26.01
- License: GNU LGPL 2.1 or later, plus the BSD 3-clause and BSD 2-clause
  licenses for some parts, and the **unRAR license restriction**: the RAR
  decompression code may not be used to develop a RAR (WinRAR) compatible
  archiver. The full text is installed as `bin/License.txt`.

Riddle-RAR calls 7-Zip as a separate program and does not change it. You can
replace `bin/7z.exe` and `bin/7z.dll` with any other 7-Zip build of your own.

## Rust and JavaScript libraries

The app is built with Tauri, tar, flate2, xz2 (liblzma), bzip2, zstd, walkdir,
serde, reed-solomon-erasure, sha2, crc32fast, winreg and other crates and npm packages, each under MIT, Apache-2.0 or BSD
licenses. Run `cargo tree` in `src-tauri` and `npm ls` for the full list.

## Trademarks

RAR and WinRAR are trademarks of their owners. Riddle-RAR is an independent
project, is not affiliated with RARLAB or WinRAR, and contains no WinRAR code.
