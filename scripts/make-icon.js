// Generate FireDrill's app icon as a 1024x1024 PNG, with no dependencies.
//
// `cargo tauri icon` needs one square source image and produces the whole set
// including the .icns, in pure Rust — no Xcode, no iconutil. This script makes
// that source image so icon generation never depends on a binary asset checked
// into the repo.
import { deflateSync, crc32 } from "node:zlib";
import { writeFileSync } from "node:fs";

const SIZE = 1024;

// Dark slate ground with an amber ring: legible at 16px in a menu bar, and
// distinguishable from the blue-and-white crowd of backup utilities.
const BACKGROUND = [17, 19, 24];
const RING = [240, 138, 46];
const CORE = [225, 74, 44];

const pixels = Buffer.alloc(SIZE * SIZE * 4);
const centre = SIZE / 2;
const ringOuter = SIZE * 0.38;
const ringInner = SIZE * 0.30;
const coreRadius = SIZE * 0.17;
const cornerRadius = SIZE * 0.22;

function mix(a, b, t) {
  return [0, 1, 2].map((i) => Math.round(a[i] + (b[i] - a[i]) * t));
}

// Smooth 1px coverage so edges are not jagged at small sizes.
function coverage(distance, radius) {
  return Math.min(1, Math.max(0, radius + 0.5 - distance));
}

for (let y = 0; y < SIZE; y++) {
  for (let x = 0; x < SIZE; x++) {
    const dx = x - centre + 0.5;
    const dy = y - centre + 0.5;
    const distance = Math.hypot(dx, dy);

    let colour = BACKGROUND;
    const inRing = coverage(distance, ringOuter) * (1 - coverage(distance, ringInner));
    if (inRing > 0) colour = mix(colour, RING, inRing);
    const inCore = coverage(distance, coreRadius);
    if (inCore > 0) colour = mix(colour, CORE, inCore);

    // Rounded-square mask, so the macOS icon grid crops cleanly.
    const mx = Math.max(Math.abs(dx) - (centre - cornerRadius), 0);
    const my = Math.max(Math.abs(dy) - (centre - cornerRadius), 0);
    const alpha = Math.round(255 * coverage(Math.hypot(mx, my), cornerRadius));

    const offset = (y * SIZE + x) * 4;
    pixels[offset] = colour[0];
    pixels[offset + 1] = colour[1];
    pixels[offset + 2] = colour[2];
    pixels[offset + 3] = alpha;
  }
}

// PNG scanlines carry a leading filter byte; 0 means "no filter".
const raw = Buffer.alloc(SIZE * (SIZE * 4 + 1));
for (let y = 0; y < SIZE; y++) {
  raw[y * (SIZE * 4 + 1)] = 0;
  pixels.copy(raw, y * (SIZE * 4 + 1) + 1, y * SIZE * 4, (y + 1) * SIZE * 4);
}

function chunk(type, data) {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
  const check = Buffer.alloc(4);
  check.writeUInt32BE(crc32(body) >>> 0);
  return Buffer.concat([length, body, check]);
}

const header = Buffer.alloc(13);
header.writeUInt32BE(SIZE, 0);
header.writeUInt32BE(SIZE, 4);
header[8] = 8;   // bit depth
header[9] = 6;   // colour type: RGBA
const png = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  chunk("IHDR", header),
  chunk("IDAT", deflateSync(raw, { level: 9 })),
  chunk("IEND", Buffer.alloc(0)),
]);

const out = process.argv[2] ?? "app/src-tauri/icons/source.png";
writeFileSync(out, png);
console.log(`wrote ${out} (${SIZE}x${SIZE}, ${(png.length / 1024).toFixed(1)} KB)`);
