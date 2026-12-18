// Downloads the pinned official 7-Zip release into src-tauri/bin so it can be
// bundled with Riddle-RAR. Every download is checked against a SHA-256 hash.
//
//   npm run fetch-7zip
//
// Windows: 7z.exe + 7z.dll + 7z.sfx + License.txt (taken from the official installer)
// Linux:   7zz (for development and tests)

import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, copyFileSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const VERSION = "26.01";
const TAG = VERSION.replace(".", "");
const BASE = `https://github.com/ip7z/7zip/releases/download/${VERSION}`;
const FILES = {
  installer: { name: `7z${TAG}-x64.exe`, sha256: "d64a0468f5b5b0b0fc5b2188450bcd655b70809d97b1c4535f2884635094377d" },
  reducer: { name: "7zr.exe", sha256: "abcf64ae1cbafddb5395e4cdd3bdc7e3e0561d54a0c6380e3dd43bdbffe519a2" },
  linux: { name: `7z${TAG}-linux-x64.tar.xz`, sha256: "8ea0fc8a135e7b848e80a4116fe22dff56c8c4518dde1f43cce67f4e340b437a" },
};

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const binDir = join(root, "src-tauri", "bin");
mkdirSync(binDir, { recursive: true });
const work = mkdtempSync(join(tmpdir(), "riddlerar-7zip-"));

async function download(file) {
  const url = `${BASE}/${file.name}`;
  process.stdout.write(`Downloading ${url} ... `);
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
  const buf = Buffer.from(await res.arrayBuffer());
  const hash = createHash("sha256").update(buf).digest("hex");
  if (hash !== file.sha256) throw new Error(`SHA-256 mismatch for ${file.name}: got ${hash}`);
  const out = join(work, file.name);
  writeFileSync(out, buf);
  console.log("ok");
  return out;
}

function findSevenZip() {
  const candidates = [process.env.SEVENZIP, "C:\\Program Files\\7-Zip\\7z.exe", "7z"];
  for (const c of candidates) {
    if (!c) continue;
    try {
      execFileSync(c, ["i"], { stdio: "ignore" });
      return c;
    } catch {
      /* try next */
    }
  }
  return null;
}

try {
  if (process.platform === "win32") {
    const have = ["7z.exe", "7z.dll", "7z.sfx"].every((f) => existsSync(join(binDir, f)));
    if (have && !process.argv.includes("--force")) {
      console.log("7-Zip is already in src-tauri/bin (use --force to refresh).");
    } else {
      const installer = await download(FILES.installer);
      // The installer is a 7z self-extractor; unpack only what Riddle-RAR needs.
      const extractor = findSevenZip() ?? (await download(FILES.reducer));
      execFileSync(extractor, ["x", "-y", `-o${binDir}`, installer, "7z.exe", "7z.dll", "7z.sfx", "License.txt"], { stdio: "inherit" });
      console.log(`7-Zip ${VERSION} ready in ${binDir}`);
    }
  } else if (process.platform === "linux") {
    const archive = await download(FILES.linux);
    execFileSync("tar", ["-xJf", archive, "-C", work, "7zz", "License.txt"], { stdio: "inherit" });
    copyFileSync(join(work, "7zz"), join(binDir, "7zz"));
    copyFileSync(join(work, "License.txt"), join(binDir, "License.txt"));
    execFileSync("chmod", ["+x", join(binDir, "7zz")]);
    console.log(`7-Zip ${VERSION} ready in ${binDir}`);
  } else {
    console.log("On macOS, install 7-Zip with `brew install sevenzip`; Riddle-RAR finds 7zz on PATH.");
  }
} finally {
  rmSync(work, { recursive: true, force: true });
}
