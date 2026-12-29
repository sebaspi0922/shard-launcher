// Checks how the page reads worlds, with chunks made here in the three formats that it knows.
// `cargo test -p lcore world_viewer` runs it; by hand: node core/src/world_viewer/tests/reader.mjs

import assert from 'node:assert/strict';
import { deflateSync, gzipSync } from 'node:zlib';

import { ChunkStore, DAMAGED } from '../page/chunks.mjs';
import { NO_HEIGHT, TILE, buildMap } from '../page/map.mjs';
import { VERTEX_BYTES, buildMesh } from '../page/mesh.mjs';
import { biomeTint } from '../page/palette.mjs';
import { Tiles } from '../page/tiles.mjs';

// ---------- Writing worlds ----------

/** A tag of NBT: its number and its bytes. */
const tag = (id, ...parts) => ({ id, bytes: Buffer.concat(parts) });
const number = (size, method, value) => {
  const bytes = Buffer.alloc(size);
  bytes[method](value);
  return bytes;
};
const u16 = (value) => number(2, 'writeUInt16BE', value);
const i32 = (value) => number(4, 'writeInt32BE', value);
const text = (value) => Buffer.concat([u16(Buffer.byteLength(value)), Buffer.from(value)]);

const nbt = {
  byte: (value) => tag(1, number(1, 'writeInt8', value)),
  int: (value) => tag(3, i32(value)),
  string: (value) => tag(8, text(value)),
  list: (items) => tag(
    9, Buffer.from([items[0]?.id ?? 0]), i32(items.length), ...items.map((item) => item.bytes),
  ),
  compound: (fields) => tag(10, ...Object.entries(fields).flatMap(
    ([key, value]) => [Buffer.from([value.id]), text(key), value.bytes],
  ), Buffer.from([0])),
  longs: (values) => tag(
    12, i32(values.length), ...values.map((value) => number(8, 'writeBigUInt64BE', value)),
  ),
  file: (root) => Buffer.concat([Buffer.from([10, 0, 0]), root.bytes]),
};

/** Packs indices in longs. Until 1.16 an index could be split between two. */
function pack(indices, bits, padded) {
  const perLong = Math.floor(64 / bits);
  const length = padded ? Math.ceil(indices.length / perLong) : (indices.length * bits) / 64;
  const longs = Array(length).fill(0n);
  indices.forEach((index, i) => {
    const at = padded ? Math.floor(i / perLong) * 64 + (i % perLong) * bits : i * bits;
    const [long, shift] = [Math.floor(at / 64), at % 64];
    longs[long] |= (BigInt(index) << BigInt(shift)) & 0xffffffffffffffffn;
    if (shift + bits > 64) longs[long + 1] |= BigInt(index) >> BigInt(64 - shift);
  });
  return longs;
}

/** Enough blocks for indices of 5 bits, that don't fit evenly in a long. */
const PALETTE = ['air', 'stone', 'red_wool', ...Array.from({ length: 17 }, (_, i) => `filler_${i}`)]
  .map((name) => `minecraft:${name}`);
const [AIR, STONE, WOOL] = [0, 1, 2];
const FLOOR = 7;
const HOUSE = { x: 3, y: 8, z: 5 };

/** Stone up to y 71 and a block of red wool on top. */
function indices() {
  const out = [];
  for (let y = 0; y < 16; y++) {
    for (let z = 0; z < 16; z++) {
      for (let x = 0; x < 16; x++) {
        const isHouse = x === HOUSE.x && y === HOUSE.y && z === HOUSE.z;
        out.push(isHouse ? WOOL : y <= FLOOR ? STONE : AIR);
      }
    }
  }
  return out;
}

const named = (name) => nbt.compound({ Name: nbt.string(name) });

/** A chunk says where it goes. */
const HERE = { xPos: nbt.int(0), zPos: nbt.int(0) };

const FORMATS = {
  '1.13': (status) => nbt.compound({
    DataVersion: nbt.int(1519),
    Level: nbt.compound({
      ...HERE,
      Status: nbt.string(status ?? 'postprocessed'),
      Sections: nbt.list([nbt.compound({
        Y: nbt.byte(4),
        Palette: nbt.list(PALETTE.map(named)),
        BlockStates: nbt.longs(pack(indices(), 5, false)),
      })]),
    }),
  }),
  '1.21': (status) => modern(4189, status, PALETTE.map(named)),
  '26.4': (status) => modern(5000, status, PALETTE.map((name) => nbt.string(name))),
};

function modern(version, status, palette) {
  return nbt.compound({
    DataVersion: nbt.int(version),
    ...HERE,
    Status: nbt.string(status ?? 'minecraft:full'),
    sections: nbt.list([nbt.compound({
      Y: nbt.byte(4),
      block_states: nbt.compound({
        palette: nbt.list(palette), data: nbt.longs(pack(indices(), 5, true)),
      }),
      biomes: nbt.compound({ palette: nbt.list([nbt.string('minecraft:plains')]) }),
    })]),
  });
}

const BIOMES = ['minecraft:desert', 'minecraft:jungle'];
/** Which of the two biomes there is in a place. No axis can be mistaken for another. */
const biomeAt = (x, y, z) => ((3 * x + 5 * z + 7 * y) >> 1) & 1;

/** A floor of grass at y 71 with two biomes, that change every `side` blocks. */
function meadow(version, side) {
  const [blocks, biomes] = [[], []];
  for (let i = 0; i < 4096; i++) blocks.push(i >> 8 === FLOOR ? 1 : 0);
  const count = 16 / side;
  for (let y = 0; y < count; y++) {
    for (let z = 0; z < count; z++) {
      for (let x = 0; x < count; x++) biomes.push(biomeAt(x, y, z));
    }
  }
  const strings = (names) => nbt.list(names.map((name) => nbt.string(name)));
  const names = ['minecraft:air', 'minecraft:grass_block'];
  return nbt.compound({
    DataVersion: nbt.int(version),
    ...HERE,
    Status: nbt.string('minecraft:full'),
    sections: nbt.list([nbt.compound({
      Y: nbt.byte(4),
      block_states: nbt.compound({
        palette: version < 5000 ? nbt.list(names.map(named)) : strings(names),
        data: nbt.longs(pack(blocks, 4, true)),
      }),
      biomes: nbt.compound({ palette: strings(BIOMES), data: nbt.longs(pack(biomes, 1, true)) }),
    })]),
  });
}

/** A region file with a single chunk, the first one. */
function regionWith(chunk, kind = 2) {
  const compress = { 1: gzipSync, 2: deflateSync, 3: (bytes) => bytes }[kind];
  const content = compress(nbt.file(chunk));
  const sectors = Math.ceil((content.length + 5) / 4096);
  const region = Buffer.alloc((2 + sectors) * 4096);
  region.writeUInt32BE((2 << 8) | sectors, 0);
  region.writeUInt32BE(content.length + 1, 2 * 4096);
  region[2 * 4096 + 4] = kind;
  content.copy(region, 2 * 4096 + 5);
  return new Uint8Array(region);
}

// ---------- Reading them ----------

const storeOf = (region) => new ChunkStore(async () => region, 16);
const read = (region) => storeOf(region).chunk(0, 0);
/** `count` places with a single chunk. */
const only = (chunk, count, at) => Object.assign(Array(count).fill(null), { [at]: chunk });

/** The blocks under the faces of a mesh that look up, and their color. */
function* topFaces(mesh) {
  const view = new DataView(mesh.buffer);
  for (let quad = 0; quad < mesh.length; quad += 4 * VERTEX_BYTES) {
    if ((mesh[quad + 7] & 7) !== 2) continue;
    const corners = [0, 1, 2, 3].map((i) => quad + i * VERTEX_BYTES);
    const [xs, zs] = [0, 4].map((axis) => corners.map((at) => view.getInt16(at + axis, true) / 16));
    const color = (mesh[quad + 8] << 16) | (mesh[quad + 9] << 8) | mesh[quad + 10];
    for (let z = Math.min(...zs); z < Math.max(...zs); z++) {
      for (let x = Math.min(...xs); x < Math.max(...xs); x++) yield { x, z, color };
    }
  }
}

const tests = {
  async 'the three formats give the same world'() {
    const maps = [];
    for (const [version, chunk] of Object.entries(FORMATS)) {
      const map = buildMap(only(await read(regionWith(chunk())), 16, 0));
      const height = (x, z) => map.heights[z * TILE + x];
      assert.equal(height(HOUSE.x, HOUSE.z), 64 + HOUSE.y, `${version}: the house`);
      assert.equal(height(0, 0), 64 + FLOOR, `${version}: the floor`);
      assert.equal(height(16, 0), NO_HEIGHT, `${version}: a chunk that is not there`);
      const [red, green, blue] = map.colors.subarray(4 * (HOUSE.z * TILE + HOUSE.x));
      assert.ok(red > 2 * green && red > 2 * blue, `${version}: the wool is red`);
      maps.push(map);
    }
    assert.deepEqual(maps[1], maps[0]);
    assert.deepEqual(maps[2], maps[0]);
  },

  async 'a chunk becomes blocks'() {
    const mesh = buildMesh(only(await read(regionWith(FORMATS['1.21']())), 36, 7));
    assert.ok(mesh.solid.length > 0);
    assert.equal(mesh.water.length, 0);
  },

  async 'the grass has the tint of its biome, by cubes of 4 blocks or by blocks'() {
    for (const [version, side] of [[4189, 4], [5141, 1]]) {
      const chunk = await read(regionWith(meadow(version, side)));
      const tint = (x, z) => biomeTint(
        BIOMES[biomeAt(Math.floor(x / side), Math.floor(FLOOR / side), Math.floor(z / side))],
      );
      const map = buildMap(only(chunk, 16, 0));
      for (let z = 0; z < 16; z++) {
        for (let x = 0; x < 16; x++) {
          const [red, green, blue] = map.colors.subarray(4 * (z * TILE + x));
          const color = (red << 16) | (green << 8) | blue;
          assert.equal(color, tint(x, z), `${version}: the map at ${x}, ${z}`);
        }
      }
      let seen = 0;
      for (const { x, z, color } of topFaces(buildMesh(only(chunk, 36, 7)).solid)) {
        assert.equal(color, tint(x, z), `${version}: the block at ${x}, ${z}`);
        seen++;
      }
      assert.equal(seen, 256, `${version}: all the blocks`);
    }
  },

  async 'the three compressions'() {
    for (const kind of [1, 2, 3]) {
      assert.equal((await read(regionWith(FORMATS['1.21'](), kind))).sections.length, 1);
    }
  },

  async 'what the game has not finished is not shown'() {
    assert.equal(await read(regionWith(FORMATS['1.21']('minecraft:noise'))), null);
  },

  async 'a region that is missing or empty has no chunks'() {
    assert.equal(await read(null), null);
    assert.equal(await read(new Uint8Array(0)), null);
    assert.equal(await read(new Uint8Array(8192)), null);
  },

  async 'a region half written is damaged, and is read again when asked'() {
    const whole = regionWith(FORMATS['1.21']());
    const garbage = whole.slice();
    garbage.fill(0xa5, 2 * 4096 + 5);
    const lying = whole.slice();
    new DataView(lying.buffer).setInt32(2 * 4096, 0x7fffffff);
    for (const bad of [whole.slice(0, 100), whole.slice(0, 2 * 4096 + 50), garbage, lying]) {
      assert.equal(await read(bad), DAMAGED);
    }
    let now = garbage;
    const store = new ChunkStore(async () => now, 16);
    assert.equal(await store.chunk(0, 0), DAMAGED);
    now = whole;
    store.forget(0, 0);
    assert.equal((await store.chunk(0, 0)).sections.length, 1);
  },

  async 'a chunk from somewhere else is damaged'() {
    // The game reuses the place of a chunk that it moved, maybe while the file is being read.
    const region = regionWith(FORMATS['1.21']());
    region.copyWithin(4, 0, 4);
    const store = storeOf(region);
    assert.equal((await store.chunk(0, 0)).sections.length, 1);
    assert.equal(await store.chunk(1, 0), DAMAGED);
    assert.equal(await storeOf(region).chunk(32, 0), DAMAGED);
  },

  async 'a damaged tile is read again for the map and for the blocks'() {
    const camera = { x: 0, z: 0, relief: 1, distance: 100, fogDistance: 1000, sees: () => true };
    const tiles = new Tiles([[0, 0, '1']], {}, 1);
    const missing = (now) => tiles.missing(camera, 224, now);
    const answer = (job, now) => tiles.receive(
      { task: job.task, tx: 0, tz: 0, result: null, damaged: true }, now,
    );
    const first = missing(0);
    assert.equal(first.length, 2);
    first.forEach((job) => tiles.asked(job));
    first.forEach((job) => answer(job, 0));
    assert.equal(missing(0).length, 0);
    // There is only room for one of them: the other one stays for later.
    const [one, other] = missing(Tiles.RETRY_AFTER);
    tiles.asked(one);
    assert.deepEqual(missing(Tiles.RETRY_AFTER).map(({ task }) => task), [other.task]);
  },

  async 'lengths that lie do not take the memory'() {
    const huge = tag(12, i32(0x7fffffff));
    const chunk = nbt.compound({ ...HERE, sections: huge });
    assert.equal(await read(regionWith(chunk)), DAMAGED);
  },
};

for (const [name, test] of Object.entries(tests)) {
  await test();
  console.log(`ok  ${name}`);
}
