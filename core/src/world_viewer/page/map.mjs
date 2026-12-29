// The world seen from above: color and height of the top block of each column.

import { KIND, TINT, hasWater, kindOf, states } from './blocks.mjs';
import { mix } from './palette.mjs';

/** Side of a tile in blocks: 4x4 chunks. Everything is loaded and drawn by tiles. */
export const TILE = 64;
/** Height of a column with nothing in it. */
export const NO_HEIGHT = -999;
const LOWEST = -64;
const WATER = 0x2f5fc0;
/** Alpha of the columns with water, which the terrain draws flat. */
const WATER_ALPHA = 128;

/** Tint of a block of a section: they are by blocks, or by cubes of 4 blocks. */
export function tintAt(tints, x, y, z) {
  if (typeof tints === 'number') return tints;
  const { list, places } = tints;
  if (places.length > 64) return list[places[(y << 8) | (z << 4) | x]];
  return list[places[((y >> 2) << 4) | ((z >> 2) << 2) | (x >> 2)]];
}

/** Top block of a column, and the water over it. */
function topOf(sections, x, z) {
  let water = 0;
  let waterY = 0;
  for (let s = sections.length - 1; s >= 0; s--) {
    const { blocks, fill, tints, y: sectionY } = sections[s];
    for (let y = 15; y >= 0; y--) {
      const id = blocks ? blocks[(y << 8) | (z << 4) | x] : fill;
      const kind = kindOf[id];
      const passes = kind === KIND.EMPTY || kind === KIND.CROSS || kind === KIND.WATER;
      if (!passes) {
        const block = states[id];
        return { block, y: 16 * sectionY + y, tint: tintAt(tints, x, y, z), water, waterY };
      }
      if (hasWater[id]) {
        if (!water) waterY = 16 * sectionY + y;
        water++;
      }
    }
  }
  return { block: null, y: LOWEST, tint: 0, water, waterY };
}

function colorOf({ block, tint, water }) {
  let color = block ? block.topColor : 0;
  if (block?.tint === TINT.FOLIAGE) color = mix(tint, 0x2f5a1c, 0.55);
  else if (block?.tint === TINT.GRASS) color = tint;
  else if (block?.leaves) color = mix(color, 0, 0.2);
  return water ? mix(color, WATER, Math.min(0.92, 0.5 + water * 0.035)) : color;
}

/** `chunks` are the 16 of the tile, by rows. Null if none of them has anything. */
export function buildMap(chunks) {
  if (!chunks.some((chunk) => chunk?.sections.length)) return null;
  const colors = new Uint8Array(TILE * TILE * 4);
  const heights = new Int16Array(TILE * TILE).fill(NO_HEIGHT);
  chunks.forEach((chunk, n) => {
    if (!chunk?.sections.length) return;
    const left = (n & 3) * 16;
    const top = (n >> 2) * 16;
    for (let z = 0; z < 16; z++) {
      for (let x = 0; x < 16; x++) {
        const column = topOf(chunk.sections, x, z);
        const color = colorOf(column);
        const at = (top + z) * TILE + left + x;
        colors[4 * at] = color >> 16;
        colors[4 * at + 1] = (color >> 8) & 255;
        colors[4 * at + 2] = color & 255;
        colors[4 * at + 3] = column.water ? WATER_ALPHA : 255;
        heights[at] = column.water ? column.waterY : column.y;
      }
    }
  });
  return { colors, heights };
}
