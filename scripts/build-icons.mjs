// Builds the app icons from the vector sources in assets/.
//
//   npx tauri icon assets/icon.svg -o src-tauri/icons   (all sizes, full maze badge)
//   node scripts/build-icons.mjs                         (then this)
//
// At small sizes the circuit maze in the badge turns to noise, so this redraws
// those sizes from simpler versions of the same design and rebuilds icon.ico:
//   16-32 px  assets/icon-small.svg   bold "R" in a broken ring
//   40-96 px  assets/icon-medium.svg  "R" with two rings of the maze
//   128+ px   assets/icon.svg         the full logo
// Android and iOS folders that `tauri icon` also writes are not used.

import { readFileSync, writeFileSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Resvg } from "@resvg/resvg-js";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const icons = join(root, "src-tauri", "icons");
const svg = (name) => readFileSync(join(root, "assets", name), "utf8");
const sources = { small: svg("icon-small.svg"), medium: svg("icon-medium.svg"), full: svg("icon.svg") };

const sourceFor = (size) => (size <= 32 ? sources.small : size <= 96 ? sources.medium : sources.full);
const render = (size) =>
  new Resvg(sourceFor(size), { fitTo: { mode: "width", value: size }, background: "rgba(0,0,0,0)" }).render().asPng();

// Windows picks the closest frame, so give it the in-between sizes too.
const ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 72, 96, 128, 256];
const frames = ICO_SIZES.map((size) => ({ size, png: render(size) }));

// ICO with PNG frames: 6-byte header, 16 bytes per frame, then the PNGs.
const header = Buffer.alloc(6 + 16 * frames.length);
header.writeUInt16LE(0, 0);
header.writeUInt16LE(1, 2);
header.writeUInt16LE(frames.length, 4);
let offset = header.length;
frames.forEach(({ size, png }, i) => {
  const e = 6 + 16 * i;
  header.writeUInt8(size >= 256 ? 0 : size, e);
  header.writeUInt8(size >= 256 ? 0 : size, e + 1);
  header.writeUInt16LE(1, e + 4); // planes
  header.writeUInt16LE(32, e + 6); // bits per pixel
  header.writeUInt32LE(png.length, e + 8);
  header.writeUInt32LE(offset, e + 12);
  offset += png.length;
});
writeFileSync(join(icons, "icon.ico"), Buffer.concat([header, ...frames.map((f) => f.png)]));

// Small PNGs that Windows and the Store show at those sizes.
for (const [file, size] of [
  ["32x32.png", 32],
  ["64x64.png", 64],
  ["Square30x30Logo.png", 30],
  ["Square44x44Logo.png", 44],
  ["Square71x71Logo.png", 71],
  ["Square89x89Logo.png", 89],
  ["StoreLogo.png", 50],
]) {
  writeFileSync(join(icons, file), render(size));
}

for (const dir of ["android", "ios"]) rmSync(join(icons, dir), { recursive: true, force: true });
console.log(`icon.ico: ${ICO_SIZES.join(", ")} px`);
