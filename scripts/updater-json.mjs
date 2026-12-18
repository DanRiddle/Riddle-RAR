// Writes out/latest.json, the file installed copies of Riddle RAR download to
// learn about a new version. Run after `tauri build` with signing enabled:
// it reads the installers and their .sig files from the bundle folder.
//
//   node scripts/updater-json.mjs <out dir>

import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2] ?? join(root, "out");
const { version } = JSON.parse(readFileSync(join(root, "src-tauri", "tauri.conf.json"), "utf8"));
const bundle = join(root, "src-tauri", "target", "release", "bundle");
const base = `https://github.com/DanRiddle/Riddle-RAR/releases/download/v${version}`;

function signed(kind, ext) {
  const dir = join(bundle, kind);
  const file = readdirSync(dir).find((f) => f.endsWith(ext) && f.includes(version));
  if (!file) throw new Error(`No ${ext} for version ${version} in ${dir}`);
  const signature = readFileSync(join(dir, `${file}.sig`), "utf8").trim();
  // The release workflow uploads the file with dashes for spaces.
  return { signature, url: `${base}/${encodeURIComponent(file.replaceAll(" ", "-"))}` };
}

const nsis = signed("nsis", "-setup.exe");
const msi = signed("msi", ".msi");
const manifest = {
  version,
  notes: `See what's new: https://github.com/DanRiddle/Riddle-RAR/releases/tag/v${version}`,
  pub_date: new Date().toISOString(),
  platforms: {
    // Copies installed with the .exe installer use the first entry, .msi
    // installs the second; anything else falls back to the .exe.
    "windows-x86_64-nsis": nsis,
    "windows-x86_64-msi": msi,
    "windows-x86_64": nsis,
  },
};
writeFileSync(join(outDir, "latest.json"), JSON.stringify(manifest, null, 2));
console.log(`latest.json written for ${version}`);
