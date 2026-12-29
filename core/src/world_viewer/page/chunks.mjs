// Reads chunks out of the region files of a world (Anvil, Minecraft 1.13 and later).

import { KIND, kindOf, stateId } from './blocks.mjs';
import { inflate, readNbt } from './nbt.mjs';
import { DEFAULT_TINT, biomeTint } from './palette.mjs';

const SECTOR = 4096;
const REGION_HEADER = 2 * SECTOR;
const SECTION_BLOCKS = 4096;
/** Biomes of a section, one for each 4x4x4 blocks. From 26.4 there is one for each block. */
const SECTION_BIOMES = 64;
/** From this version (20w17a) an index of a palette is never split between two longs. */
const PADDED_INDICES = 2529;
/** Region files that a worker keeps in memory. Its neighbors are read together. */
const MAX_REGION_BYTES = 32 * 1024 * 1024;

const FIELDS = new Set([
  'DataVersion', 'sections', 'Sections', 'Level', 'Status', 'status', 'Y', 'block_states',
  'biomes', 'xPos', 'zPos', 'palette', 'data', 'Palette', 'BlockStates', 'Name', 'Properties',
]);
const wanted = (key, depth) => depth > 3 || FIELDS.has(key);

const MISSING_BYTES = new Uint8Array(0);
/** A chunk that can't be right: the game may be halfway through writing it. */
export const DAMAGED = { sections: [], damaged: true };

/**
 * Reads the indices that `longs` packs, `bits` each, and gives `out` what each one stands for.
 */
function unpack(longs, bits, values, out, padded) {
  const mask = (1 << bits) - 1;
  const perLong = Math.floor(64 / bits);
  for (let i = 0; i < out.length; i++) {
    const long = padded ? Math.floor(i / perLong) : Math.floor((i * bits) / 64);
    const shift = padded ? (i % perLong) * bits : (i * bits) % 64;
    const high = longs[2 * long];
    const low = longs[2 * long + 1];
    let value = low;
    if (shift >= 32) value = high >>> (shift - 32);
    else if (shift) value = (low >>> shift) | (high << (32 - shift));
    if (shift + bits > 64) value |= longs[2 * long + 3] << (64 - shift);
    out[i] = values[value & mask];
  }
  return out;
}

const bitsFor = (count) => 32 - Math.clz32(count - 1);

/**
 * The tints of a section, for `tintAt`: a single one, or a list and which of them each place has.
 * The size of the data says how many places there are.
 */
function readTints(biomes) {
  if (!biomes?.palette?.length) return DEFAULT_TINT;
  const tints = biomes.palette.map((biome) => biomeTint(String(biome)));
  // Many biomes share a tint, and there are far fewer than 256.
  const list = [...new Set(tints)];
  if (list.length === 1 || !biomes.data) return tints[0];
  const bits = bitsFor(tints.length);
  const room = (biomes.data.length / 2) * Math.floor(64 / bits);
  const places = new Uint8Array(room >= SECTION_BLOCKS ? SECTION_BLOCKS : SECTION_BIOMES);
  unpack(biomes.data, bits, tints.map((tint) => list.indexOf(tint)), places, true);
  return { list, places };
}

/** `blocks` is null when the whole section is `fill`. Null if there is nothing but air. */
function readSection(section, padded) {
  const palette = section.block_states?.palette ?? section.Palette;
  if (!palette?.length) return null;
  const data = section.block_states?.data ?? section.BlockStates;
  const ids = palette.map(stateId);
  let blocks = null;
  if (ids.length > 1 && data) {
    const bits = Math.max(4, bitsFor(ids.length));
    blocks = unpack(data, bits, ids, new Uint16Array(SECTION_BLOCKS), padded);
  } else if (kindOf[ids[0]] === KIND.EMPTY) {
    return null;
  }
  return { y: (section.Y << 24) >> 24, blocks, fill: ids[0], tints: readTints(section.biomes) };
}

/**
 * Sections of the decompressed chunk of a place, from the bottom up. Null if the game has not
 * finished it.
 */
function readChunk(bytes, cx, cz) {
  const root = readNbt(bytes, wanted);
  const chunk = root.Level ?? root;
  // The game saves a chunk in the space that another one left. If that happens while the file is
  // on its way, the index still points there: the bytes are fine, but of another place.
  if (chunk.xPos !== cx || chunk.zPos !== cz) throw new Error('a chunk of another place');
  const status = chunk.Status ?? chunk.status;
  if (status && !/full|postprocessed|mobs_spawned/.test(status)) return null;
  const padded = root.DataVersion >= PADDED_INDICES;
  const sections = (chunk.sections ?? chunk.Sections ?? [])
    .map((section) => readSection(section, padded))
    .filter(Boolean)
    .sort((a, b) => a.y - b.y);
  return { sections };
}

/** Where a chunk is in its region file, or null if it has none. */
function chunkBytes(region, cx, cz) {
  const entry = 4 * ((cx & 31) + (cz & 31) * 32);
  const sector = (region[entry] << 16) | (region[entry + 1] << 8) | region[entry + 2];
  if (!sector) return null;
  const start = sector * SECTOR;
  if (start + 5 > region.length) throw new Error('the region is cut');
  const view = new DataView(region.buffer, region.byteOffset + start, 5);
  const length = view.getInt32(0) - 1;
  // Over 1 MB it goes in a file of its own, which is not read: that chunk stays empty.
  if (view.getUint8(4) & 128) return null;
  if (length <= 0 || start + 5 + length > region.length) throw new Error('the region is cut');
  return { kind: view.getUint8(4), bytes: region.subarray(start + 5, start + 5 + length) };
}

/** Values by key with a cap on what they add up to: the ones used longest ago go. */
class Recent {
  constructor(cap) {
    this.cap = cap;
    this.size = 0;
    this.items = new Map();
  }

  get(key) {
    const item = this.items.get(key);
    if (!item) return undefined;
    this.items.delete(key);
    this.items.set(key, item);
    return item.value;
  }

  set(key, value, size) {
    this.delete(key);
    this.items.set(key, { value, size });
    this.size += size;
    for (const old of this.items.keys()) {
      if (this.size <= this.cap || old === key) break;
      this.delete(old);
    }
  }

  delete(key) {
    const item = this.items.get(key);
    if (!item) return;
    this.items.delete(key);
    this.size -= item.size;
  }
}

/** Chunks of a world. `fetchRegion(rx, rz)` gives the bytes of a file, or null if it is gone. */
export class ChunkStore {
  constructor(fetchRegion, maxChunks) {
    this.fetchRegion = fetchRegion;
    this.regions = new Recent(MAX_REGION_BYTES);
    this.chunks = new Recent(maxChunks);
    this.fetching = new Map();
  }

  async region(rx, rz) {
    const key = `${rx},${rz}`;
    const kept = this.regions.get(key);
    if (kept) return kept;
    if (!this.fetching.has(key)) {
      const fetching = this.fetchRegion(rx, rz)
        .then((bytes) => {
          this.regions.set(key, bytes ?? MISSING_BYTES, bytes?.length ?? 0);
          return bytes ?? MISSING_BYTES;
        })
        .finally(() => this.fetching.delete(key));
      this.fetching.set(key, fetching);
    }
    return this.fetching.get(key);
  }

  /** A chunk: null if there is none, `DAMAGED` if it can't be read right now. */
  async chunk(cx, cz) {
    const key = `${cx},${cz}`;
    let loading = this.chunks.get(key);
    if (!loading) {
      loading = this.load(cx, cz);
      this.chunks.set(key, loading, 1);
      loading.catch(() => this.chunks.delete(key));
    }
    return loading;
  }

  async load(cx, cz) {
    const region = await this.region(cx >> 5, cz >> 5);
    if (region.length < REGION_HEADER) return region.length ? DAMAGED : null;
    try {
      const found = chunkBytes(region, cx, cz);
      return found && readChunk(await inflate(found.bytes, found.kind), cx, cz);
    } catch {
      return DAMAGED;
    }
  }

  /** Forgets the chunks of a tile and their files, so that they are read again. */
  forget(tx, tz) {
    for (let cz = 4 * tz - 1; cz < 4 * tz + 5; cz++) {
      for (let cx = 4 * tx - 1; cx < 4 * tx + 5; cx++) {
        this.chunks.delete(`${cx},${cz}`);
        this.regions.delete(`${cx >> 5},${cz >> 5}`);
      }
    }
  }
}
