// Turns a tile (64x64 blocks) into faces with their light: the 3D view.
//
// The light is not the one saved in the world. It is worked out here, over the tile and one chunk
// around it, so that the edges of two tiles match.

import {
  KIND, GLOWING, MISSING, TINT, hasWater, isOpaque, kindOf, lightOf, ringColor, states,
} from './blocks.mjs';
import { tintAt, TILE } from './map.mjs';
import { DEFAULT_TINT, TEXTURE, mix } from './palette.mjs';

const MARGIN = 16;
/** Side of the volume: the tile and one chunk on each side. */
const SIDE = TILE + 2 * MARGIN;
const LAYER = SIDE * SIDE;
export const CHUNKS_PER_SIDE = 6;

/** Light of the sky at the top. It loses 1 per block; under 15 it does not light, but it still
 * tells which caves can be seen from outside. */
const SKY = 30;
const DARK = 15;
const SKY_AT_MISSING = 28;
const LEAST_UNDER_WATER = 18;
const LEAST_UNDER_LEAVES = 20;

// Faces: 0 +x, 1 -x, 2 +y, 3 -y, 4 +z, 5 -z. 6 is a crossed plane.
const UP = 2;
const DOWN = 3;
const CROSSED = 6;
/** Steps to the neighbor of each face. */
const STEP = [1, -1, LAYER, -LAYER, SIDE, -SIDE];
/** Axes of the plane of each face (0 x, 1 y, 2 z) and their steps. */
const U_AXIS = [2, 2, 0, 0, 0, 0];
const V_AXIS = [1, 1, 2, 2, 1, 1];
const U_STEP = [SIDE, SIDE, 1, 1, 1, 1];
const V_STEP = [LAYER, LAYER, SIDE, SIDE, LAYER, LAYER];
/** Corners of each face, in the order of its triangles. */
export const CORNERS = [
  [[1, 0, 1], [1, 0, 0], [1, 1, 1], [1, 1, 0]],
  [[0, 0, 0], [0, 0, 1], [0, 1, 0], [0, 1, 1]],
  [[0, 1, 1], [1, 1, 1], [0, 1, 0], [1, 1, 0]],
  [[0, 0, 0], [1, 0, 0], [0, 0, 1], [1, 0, 1]],
  [[0, 0, 1], [1, 0, 1], [0, 1, 1], [1, 1, 1]],
  [[1, 0, 0], [0, 0, 0], [1, 1, 0], [0, 1, 0]],
];
/** The same corners with the other diagonal. */
const FLIPPED = [1, 3, 0, 2];
const STRAIGHT = [0, 1, 2, 3];
/** Shade of a corner by how many of its neighbors are free. */
const CORNER_SHADE = [95, 145, 200, 255];
const NO_SHADE = 255;
const LIT_BLOCK = 200;
const MAX_DEPTH = 30;
const WATER_COLOR = 0x3f76e4;

/** Vertices of 16 bytes: position (3 x i16), texture, face, color and shade, sky, lamp, extra. */
export const VERTEX_BYTES = 16;

export class Vertices {
  constructor(bytes) {
    this.count = 0;
    this.grow(bytes);
  }

  grow(bytes) {
    const old = this.bytes;
    this.bytes = new Uint8Array(bytes);
    if (old) this.bytes.set(old);
    this.shorts = new Int16Array(this.bytes.buffer);
  }

  push(x, y, z, face, texture, color, shade, sky, lamp, extra) {
    if ((this.count + 1) * VERTEX_BYTES > this.bytes.length) this.grow(2 * this.bytes.length);
    const short = this.count * 8;
    const byte = this.count * VERTEX_BYTES;
    const { shorts, bytes } = this;
    shorts[short] = x;
    shorts[short + 1] = y;
    shorts[short + 2] = z;
    bytes[byte + 6] = texture;
    bytes[byte + 7] = face;
    bytes[byte + 8] = color >> 16;
    bytes[byte + 9] = (color >> 8) & 255;
    bytes[byte + 10] = color & 255;
    bytes[byte + 11] = shade;
    bytes[byte + 12] = sky;
    bytes[byte + 13] = lamp;
    bytes[byte + 14] = extra;
    bytes[byte + 15] = 0;
    this.count++;
  }

  /** A copy with only what is in use. */
  take() {
    return this.bytes.slice(0, this.count * VERTEX_BYTES);
  }
}

// ---------- The volume ----------
//
// One array per property, indexed by y * LAYER + z * SIDE + x. They are kept from one tile to the
// next one, because they weigh several MB.

let blocks = new Uint16Array(0);
let skyLight;
let lampLight;
/** Not 0 where the light of the sky arrives, however weak: only that is drawn. */
let reached;
let size = 0;
let bottom = 0;
let height = 0;
let tintsOf = [];
/** What comes out of it. */
let solid;
let water;

const QUEUE_LENGTH = 1 << 22;
const QUEUE_MASK = QUEUE_LENGTH - 1;
let queue = new Int32Array(0);

/** Gives back the memory between two tiles. */
export function releaseMesher() {
  blocks = new Uint16Array(0);
  skyLight = lampLight = reached = null;
  queue = new Int32Array(0);
  tintsOf = [];
  solid = water = undefined;
}

function resize() {
  size = height * LAYER;
  if (!queue.length) queue = new Int32Array(QUEUE_LENGTH);
  if (blocks.length < size) {
    blocks = new Uint16Array(size);
    skyLight = new Uint8Array(size);
    lampLight = new Uint8Array(size);
    reached = new Uint8Array(size);
    return;
  }
  blocks.fill(0, 0, size);
  skyLight.fill(0, 0, size);
  lampLight.fill(0, 0, size);
}

function fillMissing(left, front) {
  for (let y = 0; y < height; y++) {
    for (let z = 0; z < 16; z++) {
      const row = y * LAYER + (front + z) * SIDE + left;
      blocks.fill(MISSING, row, row + 16);
    }
  }
}

function fillSection(section, lowest, left, front) {
  const floor = (section.y - lowest) * 16;
  for (let y = 0; y < 16; y++) {
    for (let z = 0; z < 16; z++) {
      const row = (floor + y) * LAYER + (front + z) * SIDE + left;
      const from = (y << 8) | (z << 4);
      if (section.blocks) blocks.set(section.blocks.subarray(from, from + 16), row);
      else blocks.fill(section.fill, row, row + 16);
    }
  }
}

/** Puts the 6x6 chunks in the volume. False if there is nothing in them. */
function fillVolume(chunks) {
  let lowest = Infinity;
  let highest = -Infinity;
  for (const chunk of chunks) {
    for (const section of chunk?.sections ?? []) {
      lowest = Math.min(lowest, section.y);
      highest = Math.max(highest, section.y);
    }
  }
  if (highest < lowest) return false;
  bottom = lowest * 16;
  height = (highest - lowest + 1) * 16 + 2;
  resize();
  tintsOf = chunks.map((chunk, n) => {
    const left = (n % CHUNKS_PER_SIDE) * 16;
    const front = Math.floor(n / CHUNKS_PER_SIDE) * 16;
    if (!chunk) {
      fillMissing(left, front);
      return null;
    }
    for (const section of chunk.sections) fillSection(section, lowest, left, front);
    return new Map(chunk.sections.map((section) => [section.y - lowest, section.tints]));
  });
  return true;
}

function tintOf(x, y, z) {
  const tints = tintsOf[(z >> 4) * CHUNKS_PER_SIDE + (x >> 4)]?.get(y >> 4);
  return tints === undefined ? DEFAULT_TINT : tintAt(tints, x & 15, y & 15, z & 15);
}

function cubeTint(block, x, y, z) {
  const tint = tintOf(x, y, z);
  return block.tint === TINT.FOLIAGE ? mix(tint, 0x2f5a1c, 0.5) : tint;
}

// ---------- Light ----------

/** Carries the light in `queue[0..count]` to its neighbors, one less per block. */
function spread(light, count) {
  let end = count;
  for (let next = 0; next < end; next++) {
    const at = queue[next & QUEUE_MASK];
    const level = light[at] - 1;
    if (level < 1) continue;
    const x = at % SIDE;
    const z = Math.floor(at / SIDE) % SIDE;
    for (let face = 0; face < 6; face++) {
      if ((face === 0 && x === SIDE - 1) || (face === 1 && x === 0)) continue;
      if ((face === 4 && z === SIDE - 1) || (face === 5 && z === 0)) continue;
      const to = at + STEP[face];
      if (to < 0 || to >= size || light[to] >= level) continue;
      if (isOpaque[blocks[to]] || blocks[to] === MISSING) continue;
      light[to] = level;
      queue[end++ & QUEUE_MASK] = to;
    }
  }
}

/** Light straight down each column. Returns the height of the first block that stops it. */
function lightColumns() {
  const stops = new Int16Array(LAYER);
  for (let column = 0; column < LAYER; column++) {
    let level = SKY;
    for (let y = height - 1; y >= 0; y--) {
      const at = y * LAYER + column;
      const id = blocks[at];
      if (isOpaque[id]) {
        stops[column] = y;
        break;
      }
      if (id === MISSING) {
        skyLight[at] = SKY_AT_MISSING;
        continue;
      }
      if (hasWater[id]) level = Math.max(level - 1, LEAST_UNDER_WATER);
      else if (states[id].leaves) level = Math.max(level - 1, LEAST_UNDER_LEAVES);
      skyLight[at] = level;
    }
  }
  return stops;
}

function lightFromSky() {
  const stops = lightColumns();
  // Only what is beside a taller column can light something that is not lit yet.
  let count = 0;
  for (let y = 0; y < height; y++) {
    for (let z = 1; z < SIDE - 1; z++) {
      for (let x = 1; x < SIDE - 1; x++) {
        const column = z * SIDE + x;
        const at = y * LAYER + column;
        if (skyLight[at] <= 1 || blocks[at] === MISSING) continue;
        const besideWall = stops[column + 1] > y || stops[column - 1] > y
          || stops[column + SIDE] > y || stops[column - SIDE] > y;
        if (besideWall) queue[count++ & QUEUE_MASK] = at;
      }
    }
  }
  spread(skyLight, count);
  for (let at = 0; at < size; at++) {
    reached[at] = skyLight[at];
    skyLight[at] = Math.max(skyLight[at] - DARK, 0);
  }
}

function lightFromLamps() {
  let count = 0;
  for (let at = 0; at < size; at++) {
    const level = lightOf[blocks[at]];
    if (!level) continue;
    lampLight[at] = level;
    queue[count++ & QUEUE_MASK] = at;
  }
  spread(lampLight, count);
}

// ---------- Faces ----------

let lowestY;
let highestY;
/** Columns of the layer whose face was already joined to that of a neighbor. */
const joined = Array.from({ length: 6 }, () => new Uint8Array(LAYER));

// Shade and light of the four corners of the face that `lightCorners` saw last.
const shade = [0, 0, 0, 0];
const sky = [0, 0, 0, 0];
const lamp = [0, 0, 0, 0];

const inside = (at) => at >= 0 && at < size;
const blocksLight = (at) => (inside(at) && isOpaque[blocks[at]] ? 1 : 0);

function lightCorners(at, face) {
  const center = at + STEP[face];
  for (let i = 0; i < 4; i++) {
    const corner = CORNERS[face][i];
    const sideways = corner[U_AXIS[face]] ? U_STEP[face] : -U_STEP[face];
    const upwards = corner[V_AXIS[face]] ? V_STEP[face] : -V_STEP[face];
    const a = center + sideways;
    const b = center + upwards;
    const c = b + sideways;
    const aBlocks = blocksLight(a);
    const bBlocks = blocksLight(b);
    const cBlocks = blocksLight(c);
    const closed = aBlocks && bBlocks;
    shade[i] = closed ? 0 : 3 - aBlocks - bBlocks - cBlocks;
    let skySum = skyLight[center];
    let lampSum = lampLight[center];
    let count = 1;
    if (!aBlocks && inside(a)) {
      skySum += skyLight[a];
      lampSum += lampLight[a];
      count++;
    }
    if (!bBlocks && inside(b)) {
      skySum += skyLight[b];
      lampSum += lampLight[b];
      count++;
    }
    if (!cBlocks && !closed && inside(c)) {
      skySum += skyLight[c];
      lampSum += lampLight[c];
      count++;
    }
    sky[i] = Math.round((skySum / count) * 17);
    lamp[i] = Math.round((lampSum / count) * 17);
  }
}

function openAir() {
  shade.fill(3);
  sky.fill(255);
  lamp.fill(0);
}

const same = (v) => v[0] === v[1] && v[1] === v[2] && v[2] === v[3];
const evenlyLit = () => same(shade) && same(sky) && same(lamp);

/** Color and texture of a face of a cube. */
function faceLook(block, face, x, y, z) {
  let color = block.sideColor;
  let texture = block.sideTexture;
  if (face === UP) {
    color = block.topColor;
    texture = block.topTexture;
  } else if (face === DOWN) {
    color = block.bottomColor;
    texture = block.bottomTexture;
  }
  const end = (block.axis === 'x' && face < 2) || (block.axis === 'z' && face > 3);
  if (end) {
    color = ringColor(block.name);
    texture = TEXTURE.RINGS;
  }
  if (block.tint && face !== DOWN) color = cubeTint(block, x, y, z);
  return { color, texture };
}

/** Whether the texture of a lying log goes sideways on this face. */
function isTurned(block, face) {
  if (block.axis === 'x') return face > 1 ? 1 : 0;
  return block.axis === 'z' && face < 2 ? 1 : 0;
}

/** Whether the face of a cube can't be seen. */
function isHidden(block, id, face, to) {
  if (!inside(to)) return false;
  const next = blocks[to];
  if (isOpaque[next]) return true;
  if (next !== MISSING && !reached[to]) return true;
  if (block.kind !== KIND.SEE_THROUGH || kindOf[next] !== KIND.SEE_THROUGH) return false;
  const together = next === id || (block.leaves && states[next].leaves);
  if (!together) return false;
  // Between leaves, one side is enough, and none in the dark inside of a tree.
  return !block.leaves || (face & 1) === 1 || skyLight[to] < 9;
}

/** How many blocks in a row have the same face, light included. They become a single one. */
function joinRow(block, id, face, at, x, y, z, color) {
  const alongZ = face < 2;
  const step = alongZ ? SIDE : 1;
  const most = SIDE - MARGIN - (alongZ ? z : x);
  const to = at + STEP[face];
  const isInside = inside(to);
  const next = isInside ? blocks[to] : 0;
  const first = [shade[0], sky[0], lamp[0]];
  let length = 1;
  for (; length < most; length++) {
    const other = at + step * length;
    const otherTo = other + STEP[face];
    if (blocks[other] !== id) break;
    if (isInside) {
      const otherNext = blocks[otherTo];
      if (isOpaque[otherNext] || (next === MISSING) !== (otherNext === MISSING)) break;
      if (otherNext !== MISSING && !reached[otherTo]) break;
    }
    if (block.kind === KIND.SEE_THROUGH && blocks[otherTo] !== next) break;
    if (block.tint && face !== DOWN) {
      const [ox, oz] = alongZ ? [x, z + length] : [x + length, z];
      if (cubeTint(block, ox, y, oz) !== color) break;
    }
    if (isInside) lightCorners(other, face);
    if (!evenlyLit() || shade[0] !== first[0] || sky[0] !== first[1] || lamp[0] !== first[2]) break;
    joined[face][z * SIDE + x + step * length] = 1;
  }
  shade.fill(first[0]);
  sky.fill(first[1]);
  lamp.fill(first[2]);
  return length;
}

function pushCube(block, id, at, x, y, z) {
  const left = (x - MARGIN) * 16;
  const floor = (y + bottom) * 16;
  const front = (z - MARGIN) * 16;
  for (let face = 0; face < 6; face++) {
    if (joined[face][z * SIDE + x]) continue;
    const to = at + STEP[face];
    if (to < 0 || isHidden(block, id, face, to)) continue;
    const { color, texture } = faceLook(block, face, x, y, z);
    if (inside(to)) lightCorners(at, face);
    else openAir();
    const length = evenlyLit() ? joinRow(block, id, face, at, x, y, z, color) : 1;
    const lengthX = face < 2 ? 1 : length;
    const lengthZ = face < 2 ? length : 1;
    const look = face | (isTurned(block, face) << 3) | (block.accent << 4);
    // The diagonal goes where the shade changes the least.
    const order = shade[0] + shade[3] < shade[1] + shade[2] ? FLIPPED : STRAIGHT;
    for (const i of order) {
      const corner = CORNERS[face][i];
      solid.push(
        left + corner[0] * lengthX * 16, floor + corner[1] * 16, front + corner[2] * lengthZ * 16,
        look, texture, color, CORNER_SHADE[shade[i]], sky[i], lamp[i], block.light ? LIT_BLOCK : 0,
      );
    }
    lowestY = Math.min(lowestY, floor);
    highestY = Math.max(highestY, floor);
  }
}

/** Ends of the two planes of a plant: x0, z0, x1, z1. */
const PLANES = [[2, 2, 14, 14], [2, 14, 14, 2]];

function pushCross(block, at, x, y, z) {
  if (!reached[at]) return;
  const color = block.tint ? tintOf(x, y, z) : block.topColor;
  const shift = ((x * 7 + z * 13) % 5) - 2;
  const left = (x - MARGIN) * 16 + shift;
  const floor = (y + bottom) * 16;
  const front = (z - MARGIN) * 16 + shift;
  for (const [x0, z0, x1, z1] of PLANES) {
    for (let i = 0; i < 4; i++) {
      const far = i & 1;
      solid.push(
        left + (far ? x1 : x0), floor + (i > 1 ? block.height : 0), front + (far ? z1 : z0),
        CROSSED, block.topTexture, color, NO_SHADE, skyLight[at] * 17, lampLight[at] * 17,
        block.light ? LIT_BLOCK : 0,
      );
    }
  }
  highestY = Math.max(highestY, floor);
}

/** Whether light arrives at some side of a block. */
function isReachable(at) {
  return STEP.some((step) => inside(at + step) && reached[at + step]);
}

/** Light of the sky on boxes that have none of their own: that of the best side, less one. */
function skyFromSides(at) {
  let best = 0;
  for (const step of STEP) if (inside(at + step)) best = Math.max(best, skyLight[at + step] - 1);
  return best;
}

function pushBoxes(block, id, at, x, y, z) {
  if (!reached[at] && !block.light && !isReachable(at)) return;
  const ownSky = (skyLight[at] || skyFromSides(at)) * 17;
  const ownLamp = lampLight[at] * 17;
  const left = (x - MARGIN) * 16;
  const floor = (y + bottom) * 16;
  const front = (z - MARGIN) * 16;
  for (const [x0, y0, z0, x1, y1, z1, boxColor, boxTexture] of block.boxes) {
    const color = boxColor ?? block.topColor;
    const glows = boxTexture === GLOWING;
    const texture = glows ? TEXTURE.SMOOTH : boxTexture ?? block.topTexture;
    const atEdge = [x1 === 16, x0 === 0, y1 === 16, y0 === 0, z1 === 16, z0 === 0];
    // Two of the same side by side, such as slabs, hide each other's sides.
    const fullSides = block.boxes.length === 1 && y0 === 0 && y1 <= 16;
    for (let face = 0; face < 6; face++) {
      let faceSky = ownSky;
      let faceLamp = ownLamp;
      const to = at + STEP[face];
      if (atEdge[face] && inside(to)) {
        if (isOpaque[blocks[to]]) continue;
        const sideways = face !== UP && face !== DOWN;
        if (blocks[to] === id && sideways && fullSides) continue;
        faceSky = Math.max(ownSky, skyLight[to] * 17);
        faceLamp = Math.max(ownLamp, lampLight[to] * 17);
      }
      for (const corner of CORNERS[face]) {
        solid.push(
          left + (corner[0] ? x1 : x0), floor + (corner[1] ? y1 : y0),
          front + (corner[2] ? z1 : z0),
          face, texture, color, NO_SHADE, faceSky, faceLamp, glows ? 255 : 0,
        );
      }
    }
  }
  lowestY = Math.min(lowestY, floor);
  highestY = Math.max(highestY, floor);
}

/** Blocks of water from `at` down. */
function waterDepth(at) {
  let depth = 0;
  for (let k = at; k >= 0 && hasWater[blocks[k]] && depth < MAX_DEPTH; k -= LAYER) depth++;
  return depth;
}

/** Joins the surface of the blocks of water with the same depth in a row. */
function joinWater(id, at, x, z, depth) {
  const next = inside(at + LAYER) ? blocks[at + LAYER] : 0;
  const row = joined[UP];
  let length = 1;
  for (; x + length < SIDE - MARGIN; length++) {
    const other = at + length;
    const column = z * SIDE + x + length;
    if (blocks[other] !== id || blocks[other + LAYER] !== next || row[column]) break;
    if (waterDepth(other) !== depth) break;
    row[column] = 1;
  }
  return length;
}

function pushWater(block, id, at, x, y, z) {
  const above = at + LAYER < size ? blocks[at + LAYER] : 0;
  const top = hasWater[above] ? 16 : block.flowing ? 8 : 14;
  for (let face = 0; face < 6; face++) {
    if (face === DOWN) continue;
    const to = at + STEP[face];
    const next = to < size ? blocks[to] : 0;
    if (hasWater[next] || isOpaque[next]) continue;
    if (next !== MISSING && to < size && !reached[to]) continue;
    if (face === UP && joined[UP][z * SIDE + x]) continue;
    const depth = face === UP ? waterDepth(at) : 8;
    const length = face === UP ? joinWater(id, at, x, z, depth) : 1;
    const faceSky = (to < size ? skyLight[to] : 15) * 17;
    const faceLamp = (to < size ? lampLight[to] : 0) * 17;
    for (const corner of CORNERS[face]) {
      water.push(
        (x - MARGIN + corner[0] * length) * 16, (y + bottom) * 16 + (corner[1] ? top : 0),
        (z - MARGIN + corner[2]) * 16,
        face, TEXTURE.WATER, WATER_COLOR, NO_SHADE, faceSky, faceLamp, depth * 8,
      );
    }
  }
}

function pushBlock(at, x, y, z) {
  const id = blocks[at];
  const kind = kindOf[id];
  if (kind === KIND.EMPTY && !hasWater[id]) return;
  const block = states[id];
  if (kind === KIND.CUBE || kind === KIND.SEE_THROUGH) pushCube(block, id, at, x, y, z);
  else if (kind === KIND.CROSS) pushCross(block, at, x, y, z);
  else if (kind === KIND.BOXES) pushBoxes(block, id, at, x, y, z);
  if (hasWater[id]) pushWater(block, id, at, x, y, z);
}

/**
 * `chunks` are the 36 of the tile and around it, by rows. Null if there is nothing in them.
 * `minY` and `maxY` are the heights that the solid faces take.
 */
export function buildMesh(chunks) {
  if (!fillVolume(chunks)) return null;
  lightFromSky();
  lightFromLamps();
  solid ??= new Vertices(1 << 22);
  water ??= new Vertices(1 << 20);
  solid.count = water.count = 0;
  lowestY = 9999;
  highestY = -9999;
  for (let y = 0; y < height; y++) {
    for (const layer of joined) layer.fill(0);
    for (let z = MARGIN; z < SIDE - MARGIN; z++) {
      for (let x = MARGIN; x < SIDE - MARGIN; x++) pushBlock(y * LAYER + z * SIDE + x, x, y, z);
    }
  }
  return {
    solid: solid.take(),
    water: water.take(),
    minY: lowestY / 16,
    maxY: highestY / 16 + 2,
  };
}
