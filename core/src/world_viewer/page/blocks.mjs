// What each block looks like: its shape in 1/16 of a block, its color and its drawing.
// A block that is not here (from a mod, or newer than Shard) is a gray cube tinted by its name.

import {
  BARK, BLOCKS, DYES, FLOWERS, LEAVES, LIGHTS, ORES, PLANTS, TEXTURE, WOOD, mix,
} from './palette.mjs';

export const KIND = { EMPTY: 0, CUBE: 1, BOXES: 2, CROSS: 3, WATER: 4, SEE_THROUGH: 5 };
/** How the biome changes the color of a block. */
export const TINT = { NONE: 0, GRASS: 1, FOLIAGE: 2 };
/** Texture of a box that shines by itself. It is not a layer of the texture array. */
export const GLOWING = 99;

const STONE_GRAY = 0x8a8a8a;
const own = (table, name) => (Object.hasOwn(table, name) ? table[name] : undefined);

// ---------- Boxes ----------

/** From one corner to the other. Without color or texture it takes those of the block. */
const box = (x0, y0, z0, x1, y1, z1, color, texture) => [x0, y0, z0, x1, y1, z1, color, texture];

const SIDES = ['north', 'south', 'west', 'east'];
const LEFT_OF = { north: 'west', west: 'south', south: 'east', east: 'north' };
const RIGHT_OF = { north: 'east', east: 'south', south: 'west', west: 'north' };

/** Turns a box that was written looking north. */
function turn([x0, y0, z0, x1, y1, z1, color, texture], facing) {
  switch (facing) {
    case 'south': return [16 - x1, y0, 16 - z1, 16 - x0, y1, 16 - z0, color, texture];
    case 'west': return [z0, y0, 16 - x1, z1, y1, 16 - x0, color, texture];
    case 'east': return [16 - z1, y0, x0, 16 - z0, y1, x1, color, texture];
    default: return [x0, y0, z0, x1, y1, z1, color, texture];
  }
}

// ---------- Materials ----------

const DYED = new RegExp(
  '^(light_blue|light_gray|[a-z]+)_(wool|carpet|concrete_powder|concrete|glazed_terracotta|'
  + 'terracotta|stained_glass|bed|banner|shulker_box|candle)',
);
const DYED_TEXTURE = {
  concrete: TEXTURE.SMOOTH,
  terracotta: TEXTURE.SMOOTH,
  concrete_powder: TEXTURE.SAND,
  glazed_terracotta: TEXTURE.FRAMED,
};

function copper(name) {
  const found = name.match(/^(waxed_)?(exposed_|weathered_|oxidized_)?(cut_|chiseled_)?copper/);
  if (!found) return null;
  const age = found[2];
  return BLOCKS[age ? `${age}copper` : 'copper_block'];
}

function dyed(name) {
  const found = name.match(DYED);
  const dye = found && own(DYES, found[1]);
  if (dye === undefined || dye === null) return null;
  const color = found[2] === 'terracotta' ? mix(dye, 0x8a5a44, 0.55) : dye;
  return [color, DYED_TEXTURE[found[2]] ?? TEXTURE.WOOL];
}

function wooden(name) {
  for (const wood in WOOD) {
    const stripped = name.startsWith(`stripped_${wood}_`);
    if (!stripped && !name.startsWith(`${wood}_`)) continue;
    if (!/_(log|wood|stem|hyphae)$/.test(name)) return [WOOD[wood], TEXTURE.PLANKS];
    return [stripped ? mix(WOOD[wood], 0xffffff, 0.06) : BARK[wood], TEXTURE.BARK];
  }
  return name === 'petrified_oak' ? [WOOD.oak, TEXTURE.PLANKS] : null;
}

function worked(name) {
  if (/tile/.test(name)) return TEXTURE.TILES;
  if (/brick/.test(name)) return TEXTURE.LARGE_BRICKS;
  return /^(polished|chiseled|cut)/.test(name) ? TEXTURE.FRAMED : null;
}

/** `polished_andesite`, `mossy_stone_bricks`: the stone they are made of, worked. */
function workedStone(name) {
  const stone = name
    .replace(/^(polished|smooth|chiseled|cut|cracked|mossy|infested|gilded|tinted)_/, '')
    .replace(/_(bricks|tiles|brick|tile|pillar)$/, '');
  const names = [stone, `${stone}_block`, `${stone}s`, `${stone}_bricks`, `${stone}stone`];
  const base = names.find((n) => BLOCKS[n]);
  if (!base) return null;
  const [color, texture] = BLOCKS[base];
  return [name.startsWith('mossy') ? mix(color, 0x5e7a34, 0.3) : color, worked(name) ?? texture];
}

/** [color, texture] of what a block is made of, or null. */
function material(name) {
  const found = BLOCKS[name] ?? copper(name) ?? dyed(name) ?? wooden(name) ?? workedStone(name);
  if (found) return found;
  if (/nether_brick/.test(name)) return [/red/.test(name) ? 0x45070a : 0x2c151a, TEXTURE.BRICKS];
  if (/prismarine/.test(name)) return [0x63ab9e, TEXTURE.LARGE_BRICKS];
  if (/quartz/.test(name)) return BLOCKS.quartz_block;
  if (/froglight|glow/.test(name)) return [0xf0e0a0, TEXTURE.SMOOTH];
  return null;
}

/** Material of a slab, a stair, a door…, from the name without that part. */
const materialOf = (name) => material(name) ?? material(`${name}_planks`) ?? material(`${name}s`)
  ?? [STONE_GRAY, TEXTURE.STONE];

// ---------- One block ----------

class Block {
  constructor(name, props) {
    this.name = name;
    this.props = props;
    this.kind = KIND.CUBE;
    this.opaque = 1;
    this.light = 0;
    this.topColor = this.sideColor = this.bottomColor = 0;
    this.topTexture = this.sideTexture = this.bottomTexture = 0;
    /** Second color of the ores: 0 stone, 1 deepslate, 2 netherrack. */
    this.accent = 0;
    this.tint = TINT.NONE;
    this.boxes = null;
    this.wet = props.waterlogged === 'true';
    this.leaves = false;
    /** Height of a crop, in 1/16. */
    this.height = 16;
    /** Way that a log lies. */
    this.axis = undefined;
    this.flowing = false;
  }

  paint(color, texture) {
    this.topColor = this.sideColor = this.bottomColor = color;
    this.topTexture = this.sideTexture = this.bottomTexture = texture;
  }

  empty() {
    this.kind = KIND.EMPTY;
    this.opaque = 0;
  }

  /** A cube with holes: what is behind it shows. */
  seeThrough(color, texture) {
    this.kind = KIND.SEE_THROUGH;
    this.opaque = 0;
    this.paint(color, texture);
  }

  /** Two crossed planes. */
  cross(color, texture) {
    this.kind = KIND.CROSS;
    this.opaque = 0;
    this.paint(color, texture);
  }

  madeOf(boxes, color, texture) {
    this.kind = KIND.BOXES;
    this.opaque = 0;
    this.boxes = boxes.filter(Boolean);
    this.paint(color, texture);
  }

  /** Sides that a fence, a pane or a vine connects to. */
  connected() {
    return SIDES.filter((side) => this.props[side] === 'true');
  }
}

// Each of these returns false if the block is not one of its own. The order matters: the first
// one that takes a block decides.

const INVISIBLE = new Set([
  'air', 'cave_air', 'void_air', 'light', 'barrier', 'structure_void', 'moving_piston', 'tripwire',
  'string',
]);

function invisible(b) {
  if (!INVISIBLE.has(b.name)) return false;
  b.empty();
  return true;
}

function water(b) {
  if (b.name !== 'water' && b.name !== 'bubble_column') return false;
  b.kind = KIND.WATER;
  b.opaque = 0;
  b.paint(0x3f76e4, TEXTURE.WATER);
  b.flowing = Boolean(b.props.level) && b.props.level !== '0';
  return true;
}

function grassBlock(b) {
  if (b.name !== 'grass_block') return false;
  const snowy = b.props.snowy === 'true';
  b.topColor = b.sideColor = snowy ? 0xf0f6f7 : 0x77ab41;
  b.bottomColor = 0x866043;
  b.topTexture = b.bottomTexture = TEXTURE.GRAIN;
  b.sideTexture = TEXTURE.TURF;
  b.tint = snowy ? TINT.NONE : TINT.GRASS;
  return true;
}

function lightBlock(b) {
  const light = own(LIGHTS, b.name);
  if (!light) return false;
  b.paint(light[0], b.name === 'lava' ? TEXTURE.WATER : TEXTURE.STONE);
  b.light = b.name === 'redstone_lamp' && b.props.lit !== 'true' ? 0 : light[1];
  return true;
}

function flower(b) {
  if (b.name.startsWith('potted_')) {
    const plant = box(6, 6, 6, 10, 13, 10, 0x5a8a35, TEXTURE.LEAVES);
    b.madeOf([box(5, 0, 5, 11, 6, 11, 0x7c4536, 0), plant], 0x7c4536, TEXTURE.SMOOTH);
    return true;
  }
  const color = own(FLOWERS, b.name);
  if (color === undefined) return false;
  if (b.name === 'pink_petals' || b.name === 'wildflowers') {
    b.madeOf([box(1, 2.9, 1, 15, 3, 15)], color, TEXTURE.LEAVES);
  } else {
    b.cross(color, TEXTURE.FLOWER);
  }
  return true;
}

function creeper(b) {
  if (b.name === 'leaf_litter') {
    b.madeOf([box(0, 0, 0, 16, 0.3, 16)], PLANTS[b.name], TEXTURE.LEAVES);
    return true;
  }
  if (b.name !== 'vine' && b.name !== 'glow_lichen') return false;
  const boxes = b.connected().map((side) => turn(box(0, 0, 0, 16, 16, 0.8), side));
  if (b.props.up === 'true') boxes.push(box(0, 15.2, 0, 16, 16, 16));
  b.madeOf(boxes, PLANTS[b.name], TEXTURE.LEAVES);
  return true;
}

function plant(b) {
  const color = own(PLANTS, b.name);
  if (color === undefined && !/_(sapling|propagule)$/.test(b.name)) return false;
  if (/grass|fern|cane/.test(b.name) && !/dry|sea/.test(b.name)) b.tint = TINT.GRASS;
  if (/sea|kelp/.test(b.name)) b.wet = true;
  b.cross(color ?? 0x5a8a35, TEXTURE.GRASS);
  return true;
}

const CROPS = new RegExp(
  '^(wheat|carrots|potatoes|beetroots|torchflower_crop|pitcher_crop|nether_wart|melon_stem|'
  + 'pumpkin_stem|attached_)',
);

function crop(b) {
  if (!CROPS.test(b.name)) return false;
  const oldest = b.name === 'beetroots' || b.name === 'nether_wart' ? 3 : 7;
  const grown = Number(b.props.age ?? 7) / oldest;
  b.height = 4 + 12 * grown;
  b.cross(b.name === 'wheat' ? mix(0x4f9a2a, 0xdcbb55, grown) : 0x4f9a2a, TEXTURE.CROP);
  return true;
}

function leaves(b) {
  if (!b.name.endsWith('_leaves')) return false;
  const tree = b.name.slice(0, -'_leaves'.length);
  b.seeThrough(own(LEAVES, tree) ?? 0x4f8a2f, TEXTURE.LEAVES);
  b.leaves = true;
  if (/^(oak|jungle|acacia|dark_oak|mangrove)$/.test(tree)) b.tint = TINT.FOLIAGE;
  return true;
}

function glass(b) {
  if (b.name.endsWith('glass')) {
    b.seeThrough(material(b.name)?.[0] ?? 0xd8eef2, TEXTURE.GLASS);
    return true;
  }
  const bars = /_bars$/.test(b.name);
  if (!bars && !b.name.endsWith('glass_pane')) return false;
  const boxes = b.connected().map((side) => turn(box(7, 0, 0, 9, 16, 9), side));
  if (!boxes.length) boxes.push(box(7, 0, 7, 9, 16, 9));
  if (bars) b.madeOf(boxes, 0x8f9294, TEXTURE.LADDER);
  else b.madeOf(boxes, material(b.name.replace('_pane', ''))?.[0] ?? 0xd8eef2, TEXTURE.GLASS);
  return true;
}

function ore(b) {
  const found = b.name.match(/^(deepslate_|nether_)?([a-z]+)_ore$/);
  const color = found && own(ORES, found[2]);
  if (color === undefined || color === null) return false;
  b.paint(color, TEXTURE.ORE);
  if (found[1]) b.accent = found[1] === 'deepslate_' ? 1 : 2;
  return true;
}

/** Where the stick of a torch on a wall starts: [x, z]. */
const WALL_TORCH = { north: [7, 13], south: [7, 1], west: [13, 7], east: [1, 7] };

function torch(b) {
  if (!b.name.endsWith('torch')) return false;
  const soul = /soul/.test(b.name);
  b.light = /redstone/.test(b.name) ? 7 : soul ? 10 : 14;
  const onWall = /wall/.test(b.name) && own(WALL_TORCH, b.props.facing);
  const [x, z] = onWall || [7, 7];
  const y = onWall ? 3 : 0;
  const flame = soul ? 0x7af0f5 : 0xffd866;
  b.madeOf([
    box(x, y, z, x + 2, y + 8, z + 2, 0x7a5a35, TEXTURE.SMOOTH),
    box(x - 0.2, y + 8, z - 0.2, x + 2.2, y + 10.4, z + 2.2, flame, GLOWING),
  ], 0xffd866, TEXTURE.SMOOTH);
  return true;
}

function lantern(b) {
  if (!b.name.endsWith('lantern')) return false;
  const iron = 0x3a4250;
  const hanging = b.props.hanging === 'true';
  const y = hanging ? 1 : 0;
  b.light = 15;
  b.madeOf([
    box(5, y, 5, 11, y + 7, 11, /soul/.test(b.name) ? 0x7ad8e0 : 0xffc45a, GLOWING),
    box(5.5, y + 7, 5.5, 10.5, y + 9, 10.5, iron, TEXTURE.SMOOTH),
    hanging && box(7.4, y + 9, 7.4, 8.6, 16, 8.6, iron, TEXTURE.SMOOTH),
  ], iron, TEXTURE.SMOOTH);
  return true;
}

function campfire(b) {
  if (!b.name.endsWith('campfire')) return false;
  b.light = b.props.lit === 'false' ? 0 : 15;
  b.madeOf([
    box(1, 0, 0, 5, 4, 16),
    box(11, 0, 0, 15, 4, 16),
    box(0, 3, 1, 16, 7, 5),
    box(0, 3, 11, 16, 7, 15),
    b.light && box(4, 4, 4, 12, 13, 12, 0xff9a2a, GLOWING),
  ], BARK.oak, TEXTURE.BARK);
  return true;
}

function slab(b) {
  const [color, texture] = materialOf(b.name.slice(0, -'_slab'.length));
  if (b.props.type === 'double') {
    b.paint(color, texture);
    return;
  }
  const y = b.props.type === 'top' ? 8 : 0;
  b.madeOf([box(0, y, 0, 16, y + 8, 16)], color, texture);
}

function stairs(b) {
  const y = b.props.half === 'top' ? 8 : 0;
  const step = 8 - y;
  const facing = b.props.facing || 'north';
  const shape = b.props.shape || 'straight';
  const boxes = [box(0, y, 0, 16, y + 8, 16)];
  const add = (x0, z0, x1, z1) => boxes.push(turn(box(x0, step, z0, x1, step + 8, z1), facing));
  if (/outer/.test(shape)) {
    if (shape === 'outer_left') add(0, 0, 8, 8);
    else add(8, 0, 16, 8);
  } else {
    add(0, 0, 16, 8);
    if (shape === 'inner_left') add(0, 8, 8, 16);
    else if (/inner/.test(shape)) add(8, 8, 16, 16);
  }
  b.madeOf(boxes, ...materialOf(b.name.slice(0, -'_stairs'.length)));
}

function fence(b) {
  const boxes = [box(6, 0, 6, 10, 16, 10)];
  for (const side of b.connected()) {
    boxes.push(turn(box(7, 6, 0, 9, 9, 6), side), turn(box(7, 12, 0, 9, 15, 6), side));
  }
  b.madeOf(boxes, ...materialOf(b.name.slice(0, -'_fence'.length)));
}

function fenceGate(b) {
  const facing = b.props.facing === 'east' || b.props.facing === 'west' ? 'east' : 'north';
  const boxes = [box(0, 5, 7, 2, 16, 9), box(14, 5, 7, 16, 16, 9)];
  if (b.props.open !== 'true') boxes.push(box(2, 6, 7, 14, 9, 9), box(2, 12, 7, 14, 15, 9));
  const material = materialOf(b.name.slice(0, -'_fence_gate'.length));
  b.madeOf(boxes.map((part) => turn(part, facing)), ...material);
}

function wall(b) {
  const boxes = b.props.up === 'false' ? [] : [box(4, 0, 4, 12, 16, 12)];
  for (const side of SIDES) {
    const height = b.props[side];
    if (!height || height === 'none' || height === 'false') continue;
    boxes.push(turn(box(5, 0, 0, 11, height === 'tall' ? 16 : 14, 8), side));
  }
  b.madeOf(boxes, ...materialOf(b.name.slice(0, -'_wall'.length)));
}

function trapdoor(b) {
  const [color] = materialOf(b.name.slice(0, -'_trapdoor'.length));
  let part = b.props.half === 'top' ? box(0, 13, 0, 16, 16, 16) : box(0, 0, 0, 16, 3, 16);
  if (b.props.open === 'true') part = turn(box(0, 0, 13, 16, 16, 16), b.props.facing || 'north');
  b.madeOf([part], color, TEXTURE.DOOR);
}

function door(b) {
  const color = b.name.startsWith('iron') ? 0xc4c4c4 : materialOf(b.name.slice(0, -5))[0];
  let facing = b.props.facing || 'north';
  if (b.props.open === 'true') {
    facing = (b.props.hinge === 'right' ? LEFT_OF : RIGHT_OF)[facing];
  }
  b.madeOf([turn(box(0, 0, 13, 16, 16, 16), facing)], color, TEXTURE.DOOR);
}

function carpet(b) {
  b.madeOf([box(0, 0, 0, 16, 1, 16)], ...(material(b.name) ?? [0x596e2d, TEXTURE.GRAIN]));
}

const SHAPES_BY_ENDING = {
  slab, stairs, fence, fence_gate: fenceGate, wall, trapdoor, door, carpet,
};

function shaped(b) {
  const ending = b.name.match(/_(slab|stairs|fence_gate|fence|wall|trapdoor|door|carpet)$/);
  if (!ending) return false;
  SHAPES_BY_ENDING[ending[1]](b);
  return true;
}

function bed(b) {
  const [color] = material(b.name) ?? [STONE_GRAY];
  const pillow = turn(box(1, 9, 1, 15, 10.5, 7, 0xf0f0f0, TEXTURE.WOOL), b.props.facing);
  const mattress = box(0, 3, 0, 16, 9, 16, color, TEXTURE.WOOL);
  b.madeOf([mattress, b.props.part === 'head' && pillow], color, TEXTURE.WOOL);
}

function chest(b) {
  const color = b.name === 'ender_chest' ? 0x24363a : 0x9a6a28;
  b.madeOf([
    box(1, 0, 1, 15, 10, 15, color, TEXTURE.FRAMED),
    box(1, 10, 1, 15, 14, 15, mix(color, 0xffffff, 0.12), TEXTURE.FRAMED),
    turn(box(7, 8, 0, 9, 12, 1, 0xc8c8c8, TEXTURE.SMOOTH), b.props.facing || 'north'),
  ], color, TEXTURE.FRAMED);
}

function button(b) {
  const name = b.name.replace(/_(button|pressure_plate)$/, '');
  const part = /plate/.test(b.name) ? box(1, 0, 1, 15, 1, 15) : box(5, 0, 6, 11, 2, 10);
  b.madeOf([part], ...materialOf(name));
}

function sign(b) {
  const name = b.name.replace(/_(wall_|hanging_|wall_hanging_)?sign$/, '');
  const boxes = /wall/.test(b.name)
    ? [turn(box(0, 4.5, 14, 16, 12, 16), b.props.facing || 'north')]
    : [box(7, 0, 7, 9, 9, 9), box(0, 9, 7, 16, 16, 9)];
  b.madeOf(boxes, ...materialOf(name));
}

function banner(b) {
  const part = /wall/.test(b.name)
    ? turn(box(1, -14, 14, 15, 14, 15), b.props.facing || 'north')
    : box(1, 2, 7, 15, 30, 8);
  b.madeOf([part], material(b.name.replace('_wall', ''))?.[0] ?? 0xffffff, TEXTURE.WOOL);
}

function soilPath(b) {
  const farmland = b.props.moisture === '7' ? 0x51301a : 0x8a6040;
  const color = b.name === 'farmland' ? farmland : 0x94793f;
  b.madeOf([box(0, 0, 0, 16, 15, 16)], color, TEXTURE.GRAIN);
}

const ALONG = {
  x: box(0, 7, 7, 16, 9, 9),
  y: box(7, 0, 7, 9, 16, 9),
  z: box(7, 7, 0, 9, 9, 16),
};

function anvil(b) {
  b.madeOf([
    box(2, 0, 2, 14, 4, 14),
    box(5, 4, 5, 11, 10, 11),
    turn(box(3, 10, 0, 13, 16, 16), b.props.facing || 'north'),
  ], 0x444444, TEXTURE.SMOOTH);
}

/** Cauldrons, hoppers and composters. */
function vessel(b) {
  const boxes = [
    box(0, 3, 0, 16, 16, 2),
    box(0, 3, 14, 16, 16, 16),
    box(0, 3, 2, 2, 16, 14),
    box(14, 3, 2, 16, 16, 14),
    box(2, 3, 2, 14, 6, 14),
  ];
  if (b.name === 'composter') b.madeOf(boxes, 0x86643a, TEXTURE.PLANKS);
  else b.madeOf(boxes, 0x4a4a4c, TEXTURE.SMOOTH);
}

function candle(b) {
  b.light = b.props.lit === 'true' ? 6 : 0;
  b.madeOf([box(7, 0, 7, 9, 6, 9)], material(b.name)?.[0] ?? 0xe8c890, TEXTURE.SMOOTH);
}

const CORAL = [
  [/tube/, 0x3a5ae0], [/brain/, 0xd060a0], [/bubble/, 0xa020a0], [/fire/, 0xb02030],
];

function coral(b) {
  const found = CORAL.find(([pattern]) => pattern.test(b.name));
  b.cross(found ? found[1] : 0xd8c040, TEXTURE.GRASS);
}

function portal(b) {
  b.light = 11;
  const part = b.props.axis === 'z' ? box(6, 0, 0, 10, 16, 16) : box(0, 0, 6, 16, 16, 10);
  b.madeOf([part], 0x7a2ad0, TEXTURE.WATER);
}

/** One box and nothing else. */
const simple = (part, color, texture) => (b) => b.madeOf([part], color, texture);

const SMALL_THINGS = new RegExp(
  '^(sea_pickle|turtle_egg|sniffer_egg|frogspawn|small_dripleaf|big_dripleaf|big_dripleaf_stem|'
  + 'azalea|flowering_azalea|cocoa|chorus|scaffolding|conduit|hanging_moss|resin_clump|'
  + 'sculk_vein|creaking_heart)',
);

/** The rest of the shapes: pattern of the name and how it is made. The first match decides. */
const SHAPES = [
  [/^snow$/, (b) => {
    const height = 2 * Number(b.props.layers || 1);
    b.madeOf([box(0, 0, 0, 16, height, 16)], 0xf6fbfb, TEXTURE.SMOOTH);
  }],
  [/_bed$/, bed],
  [/chest$/, chest],
  [/^ladder$/, (b) => {
    const part = turn(box(0, 0, 15, 16, 16, 16), b.props.facing || 'north');
    b.madeOf([part], 0x9a7848, TEXTURE.LADDER);
  }],
  [/rail$/, simple(box(0, 0, 0, 16, 1, 16), 0x9a8a72, TEXTURE.LADDER)],
  [/_(button|pressure_plate)$|^lever$/, button],
  [/sign$/, sign],
  [/banner$/, banner],
  [/^lily_pad$/, simple(box(1, 0, 1, 15, 0.5, 15), 0x2f7a2a, TEXTURE.SMOOTH)],
  [/^(farmland|dirt_path)$/, soilPath],
  [/^(iron_)?chain$/, (b) => {
    b.madeOf([own(ALONG, b.props.axis) ?? ALONG.y], 0x3a4250, TEXTURE.SMOOTH);
  }],
  [/anvil$/, anvil],
  [/^bell$/, (b) => {
    b.madeOf([box(5, 5, 5, 11, 13, 11), box(4, 4, 4, 12, 6, 12)], 0xf0c040, TEXTURE.SMOOTH);
  }],
  [/^(cauldron|hopper|composter)$|_cauldron$/, vessel],
  [/^spawner$/, (b) => b.seeThrough(0x24303c, TEXTURE.LADDER)],
  [/^flower_pot$/, simple(box(5, 0, 5, 11, 6, 11), 0x7c4536, TEXTURE.SMOOTH)],
  [/^sculk_(sensor|shrieker)|calibrated/, simple(box(0, 0, 0, 16, 8, 16), 0x0d2a30, TEXTURE.GRAIN)],
  [/^(tripwire_hook|lightning_rod)$/, simple(ALONG.y, 0xc06b4f, TEXTURE.SMOOTH)],
  [/^lectern$/, (b) => {
    const boxes = [box(0, 0, 0, 16, 2, 16), box(4, 2, 4, 12, 14, 12), box(1, 13, 2, 15, 16, 14)];
    b.madeOf(boxes, WOOD.oak, TEXTURE.PLANKS);
  }],
  [/^stonecutter$/, simple(box(0, 0, 0, 16, 9, 16), 0x7b7b7b, TEXTURE.FRAMED)],
  [/^grindstone$/, simple(box(4, 4, 2, 12, 16, 14), 0x8c8c8c, TEXTURE.STONE)],
  [/^enchanting_table$/, simple(box(0, 0, 0, 16, 12, 16), 0x3a1a24, TEXTURE.STONE)],
  [/^brewing_stand$/, (b) => {
    const rod = box(7, 2, 7, 9, 14, 9, 0xe0c050, TEXTURE.SMOOTH);
    b.madeOf([box(0, 0, 0, 16, 2, 16), rod], 0x7a7a7a, TEXTURE.STONE);
  }],
  [/^end_rod$/, (b) => {
    b.light = 14;
    b.madeOf([box(7, 0, 7, 9, 16, 9, 0xfff4e4, GLOWING)], 0xfff4e4, TEXTURE.SMOOTH);
  }],
  [/^decorated_pot$/, simple(box(1, 0, 1, 15, 16, 15), 0x8a4a34, TEXTURE.SMOOTH)],
  [/candle/, candle],
  [/pointed_dripstone|amethyst_(bud|cluster)/, (b) => {
    const color = /ameth/.test(b.name) ? 0xa678f1 : 0x866b5c;
    b.madeOf([box(5, 0, 5, 11, 16, 11)], color, TEXTURE.STONE);
  }],
  [/_(head|skull)$/, simple(box(4, 0, 4, 12, 8, 12), 0xb0b0a0, TEXTURE.SMOOTH)],
  [/coral/, coral],
  [/redstone_wire|repeater|comparator/, simple(box(1, 0, 1, 15, 1, 15), 0xa01a10, TEXTURE.GRAIN)],
  [/^(fire|soul_fire)$/, (b) => {
    b.light = 15;
    b.cross(0xff9a2a, TEXTURE.GRASS);
  }],
  [/portal/, portal],
  [SMALL_THINGS, simple(box(3, 0, 3, 13, 10, 13), 0x6a8a3a, TEXTURE.LEAVES)],
];

function otherShape(b) {
  const found = SHAPES.find(([pattern]) => pattern.test(b.name));
  if (!found) return false;
  found[1](b);
  return true;
}

/** Color of the rings of a log: that of its planks. */
export function ringColor(name) {
  const wood = name.replace(/^stripped_/, '').replace(/_(log|stem|wood|hyphae)$/, '');
  return own(WOOD, wood) ?? WOOD.oak;
}

function fullCube(b) {
  const found = material(b.name);
  if (!found) return false;
  b.paint(...found);
  const upright = (b.props.axis || 'y') === 'y';
  if (/_(log|stem)$/.test(b.name)) {
    b.axis = b.props.axis;
    if (upright) {
      b.topColor = b.bottomColor = ringColor(b.name);
      b.topTexture = b.bottomTexture = TEXTURE.RINGS;
    }
  } else if (b.name === 'podzol' || b.name === 'mycelium') {
    b.sideTexture = TEXTURE.TURF;
  } else if (b.name === 'hay_block' && upright) {
    b.topTexture = b.bottomTexture = TEXTURE.RINGS;
  } else if (b.name === 'bookshelf') {
    b.topTexture = b.bottomTexture = TEXTURE.PLANKS;
  } else if (b.name === 'cactus') {
    b.madeOf([box(1, 0, 1, 15, 16, 15)], ...found);
  }
  return true;
}

function unknown(b, id) {
  let hash = 0;
  for (const char of id) hash = (hash * 31 + char.charCodeAt(0)) >>> 0;
  b.paint(mix(STONE_GRAY, hash & 0xffffff, 0.25), TEXTURE.STONE);
  return true;
}

const DESCRIBERS = [
  invisible, water, grassBlock, lightBlock, flower, creeper, plant, crop, leaves, glass, ore, torch,
  lantern, campfire, shaped, otherShape, fullCube, unknown,
];

/** Look of the block `id` (`minecraft:oak_log`) with those properties. */
export function describeBlock(id, props) {
  const block = new Block(id.replace(/^minecraft:/, ''), props);
  DESCRIBERS.some((describe) => describe(block, id));
  return block;
}

// ---------- Every state seen ----------

/** Block states are numbers from here on, which is what the chunks keep. */
const MAX_STATES = 65536;
export const states = [];
export const kindOf = new Uint8Array(MAX_STATES);
export const isOpaque = new Uint8Array(MAX_STATES);
export const lightOf = new Uint8Array(MAX_STATES);
export const hasWater = new Uint8Array(MAX_STATES);
const known = new Map();

function register(key, block) {
  const id = states.length;
  states.push(block);
  known.set(key, id);
  kindOf[id] = block.kind;
  isOpaque[id] = block.opaque;
  lightOf[id] = block.light;
  hasWater[id] = block.wet || block.kind === KIND.WATER ? 1 : 0;
  return id;
}

/**
 * Number of an entry of a palette. Up to 1.21 it is {Name, Properties}; in 26.x, the bare name,
 * {"": name} or {id, properties}.
 */
export function stateId(entry) {
  const bare = typeof entry === 'string';
  const name = String(bare ? entry : entry.Name ?? entry.id ?? entry['']);
  const props = (bare ? null : entry.Properties ?? entry.properties) ?? {};
  let key = name;
  for (const prop in props) key += `|${prop}=${props[prop]}`;
  const id = known.get(key);
  if (id !== undefined) return id;
  // Not even the biggest modpacks come close.
  return states.length < MAX_STATES ? register(key, describeBlock(name, props)) : AIR;
}

export const AIR = stateId('minecraft:air');
/** What there is where a chunk is missing: it is neither drawn nor hides anything. */
const missing = new Block('', {});
missing.empty();
export const MISSING = register('missing', missing);
