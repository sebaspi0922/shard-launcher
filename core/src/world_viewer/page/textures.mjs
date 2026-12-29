// The drawings of the blocks, made here pixel by pixel: 16x16 each.
//
// Red is how light the pixel is, green how much it takes of the second color of the block (dirt,
// stone, a stem) and alpha 0 leaves a hole. y = 0 is the bottom.

import { TEXTURE } from './palette.mjs';

export const TEXTURE_SIDE = 16;
/** Red of a pixel that leaves the color of the block as it is. */
const PLAIN = 200;

let seed = 0;
/** 0 to 1, always the same sequence from the same seed. */
function random() {
  seed = (seed * 1103515245 + 12345) & 0x7fffffff;
  return (seed >> 8) / 0x7fffff;
}

function randomList(from, length, make) {
  seed = from;
  return Array.from({ length }, make);
}

// Each drawing gives, for a pixel and a random number, how light it is or [light, second, solid].

const PLANK_SHADES = [0.72, 1.02, 0.9, 1.1, 0.8, 1.04, 0.95, 0.74];

function planks(x, y, r) {
  if (y % 4 === 0) return 0.72;
  return x === (((y >> 2) * 5 + 3) & 15) ? 0.78 : 0.95 + r * 0.12;
}

function rings(x, y, r) {
  const distance = Math.max(Math.abs(x - 7.5), Math.abs(y - 7.5));
  if (distance > 7) return 0.55;
  return (Math.floor(distance) % 2 ? 0.86 : 1.05) + r * 0.06;
}

const cobbles = randomList(99, 11, () => [random() * 16, random() * 16, 0.82 + random() * 0.4]);

/** Stones of different shades with a dark joint between them. */
function rock(x, y, r) {
  let nearest = 99;
  let second = 99;
  let shade = 0;
  for (const [cx, cy, cobbleShade] of cobbles) {
    const dx = Math.abs(cx - x);
    const dy = Math.abs(cy - y);
    const distance = Math.min(dx, 16 - dx) + Math.min(dy, 16 - dy) * 1.2;
    if (distance < nearest) {
      second = nearest;
      nearest = distance;
      shade = cobbleShade;
    } else if (distance < second) {
      second = distance;
    }
  }
  return second - nearest < 1.1 ? 0.62 : shade + r * 0.08;
}

function largeBricks(x, y, r) {
  const column = (x + (y >> 3) * 8) & 15;
  if ((y & 7) === 0 || column === 0) return 0.66;
  return ((y & 7) === 7 ? 1.1 : 0.97) + r * 0.08;
}

function bricks(x, y, r) {
  const column = (x + ((y >> 2) & 1) * 4) & 7;
  return (y & 3) === 0 || column === 0 ? 1.22 : 0.9 + r * 0.14;
}

function glass(x, y) {
  const edge = x === 0 || y === 0 || x === 15 || y === 15;
  const shine = (x + y === 11 || x + y === 12) && x > 2 && x < 9;
  return [edge ? 1.05 : 1.2, 0, edge || shine ? 1 : 0];
}

const nuggets = randomList(5, 7, () => [1 + random() * 13, 1 + random() * 13]);

function ore(x, y, r) {
  const inNugget = nuggets.some(([nx, ny]) => Math.abs(nx - x) + Math.abs(ny - y) < 1.9);
  return inNugget ? [0.9 + r * 0.35, 0] : [0.92 + r * 0.14, 1];
}

const bladeHeights = randomList(31, 16, () => 5 + random() * 10);
const bladeGaps = Array.from({ length: 16 }, () => random());

function grass(x, y, r) {
  const solid = y < bladeHeights[x] && bladeGaps[x] > 0.3;
  return [0.62 + y * 0.035 + r * 0.1, 0, solid ? 1 : 0];
}

function flower(x, y, r) {
  const distance = Math.hypot(x - 7.5, y - 10.5);
  if (distance < 3.4) return [distance < 1.2 ? 0.8 : 1.08 + r * 0.1, 0];
  if (x > 6 && x < 9 && y < 9) return [1, 1];
  return y === 3 && x > 3 && x < 12 ? [0.9, 1] : [1, 0, 0];
}

function crop(x, y, r) {
  return [0.72 + y * 0.03 + r * 0.12, 0, x % 4 !== 3 && y < 13 + ((x * 7) % 4) ? 1 : 0];
}

function door(x, y, r) {
  if (x < 1 || x > 14 || y < 1 || y > 14 || y === 8) return 0.74;
  const panel = x > 3 && x < 12 && ((y > 2 && y < 7) || (y > 9 && y < 14));
  return (panel ? 0.88 : 1.02) + r * 0.05;
}

function ladder(x, y) {
  const post = x === 2 || x === 3 || x === 12 || x === 13;
  const rung = y % 4 === 1 || (y % 4 === 2 && x > 1 && x < 14);
  return [x === 2 || x === 13 ? 0.95 : 1.08, 0, post || rung ? 1 : 0];
}

function framed(x, y, r) {
  if (x === 0 || y === 0) return 0.78;
  return x === 15 || y === 15 ? 1.12 : 0.98 + r * 0.05;
}

function books(x, y) {
  if (y === 0 || y === 8 || y === 15) return 0.95;
  return (x * 5) % 3 === 0 ? [0.7, 0.5] : [1, (((x * 7) % 5) / 5) * 0.5 + 0.5];
}

const turfDepths = randomList(77, 16, () => 12 + Math.floor(random() * 3));

function turf(x, y, r) {
  const light = 0.84 + r * 0.3;
  return y >= turfDepths[x] ? light : [light, 1];
}

const DRAWINGS = {
  SMOOTH: (x, y, r) => 0.98 + r * 0.06,
  GRAIN: (x, y, r) => 0.84 + r * 0.32,
  PLANKS: planks,
  BARK: (x, y, r) => PLANK_SHADES[(x + ((y * 3) >> 4)) & 7] + r * 0.12,
  RINGS: rings,
  ROCK: rock,
  LARGE_BRICKS: largeBricks,
  BRICKS: bricks,
  LEAVES: (x, y, r) => [0.68 + r * 0.55, 0, r < 0.2 ? 0 : 1],
  GLASS: glass,
  SAND: (x, y, r) => 0.93 + r * 0.13,
  ORE: ore,
  WOOL: (x, y, r) => (((x >> 1) + (y >> 1)) & 1 ? 1.03 : 0.94 + r * 0.04),
  GRASS: grass,
  FLOWER: flower,
  CROP: crop,
  DOOR: door,
  LADDER: ladder,
  FRAMED: framed,
  BOOKS: books,
  TURF: turf,
  STONE: (x, y, r) => 0.9 + r * 0.1 + ((x * 3 + y * 7) % 11 < 2 ? -0.06 : 0),
  WATER: (x, y) => 0.97 + Math.sin((x + y * 2) * 0.39) * 0.04,
  HAY: (x, y) => (y === 4 || y === 11 ? 0.6 : 0.88 + ((x * 5) % 7) * 0.045),
  TILES: (x, y, r) => (y % 8 === 0 || (x + (y >> 3) * 4) % 8 === 0 ? 0.66 : 1 + r * 0.06),
};

/** RGBA pixels of every texture, one after another, in the order of `TEXTURE`. */
export function drawTextures() {
  const area = TEXTURE_SIDE * TEXTURE_SIDE;
  const pixels = new Uint8ClampedArray(area * 4 * Object.keys(TEXTURE).length);
  for (const [name, layer] of Object.entries(TEXTURE)) {
    seed = layer * 977 + 13;
    for (let i = 0; i < area; i++) {
      const drawn = DRAWINGS[name](i % TEXTURE_SIDE, Math.floor(i / TEXTURE_SIDE), random());
      const [light, second = 0, solid = 1] = Array.isArray(drawn) ? drawn : [drawn];
      const at = 4 * (layer * area + i);
      pixels[at] = Math.trunc(light * PLAIN);
      pixels[at + 1] = Math.trunc(second * 255);
      pixels[at + 3] = solid ? 255 : 0;
    }
  }
  return new Uint8Array(pixels.buffer);
}
