// Flat colors of the blocks, and which drawing each one gets. The colors were chosen to look like
// the blocks of the game: some are the average color that a block has there. The drawings are made
// in `textures.mjs`. There is no file or texture of the game here.

/** Layers of the texture array that `textures.mjs` draws. */
export const TEXTURE = {
  SMOOTH: 0, GRAIN: 1, PLANKS: 2, BARK: 3, RINGS: 4, ROCK: 5, LARGE_BRICKS: 6, BRICKS: 7,
  LEAVES: 8, GLASS: 9, SAND: 10, ORE: 11, WOOL: 12, GRASS: 13, FLOWER: 14, CROP: 15, DOOR: 16,
  LADDER: 17, FRAMED: 18, BOOKS: 19, TURF: 20, STONE: 21, WATER: 22, HAY: 23, TILES: 24,
};

/** Color of the planks of each wood. */
export const WOOD = {
  oak: 0xb08d57, spruce: 0x7a5a35, birch: 0xcdbb82, jungle: 0xa97a57, acacia: 0xb0623a,
  dark_oak: 0x4a3018, pale_oak: 0xe0d6d0, mangrove: 0x7a3a34, cherry: 0xe3b5ad, bamboo: 0xc9b255,
  crimson: 0x6d3550, warped: 0x34706c,
};

export const BARK = {
  oak: 0x6b5433, spruce: 0x3d2917, birch: 0xdcdad2, jungle: 0x5b4a1f, acacia: 0x6a6259,
  dark_oak: 0x3d2d18, pale_oak: 0x5a4f4c, mangrove: 0x57442b, cherry: 0x3b2029, bamboo: 0x86953a,
  crimson: 0x5f1d26, warped: 0x3c3a52,
};

export const LEAVES = {
  oak: 0x4f8a2f, spruce: 0x3f6a45, birch: 0x74994f, jungle: 0x3c9418, acacia: 0x7a9a30,
  dark_oak: 0x3f7424, pale_oak: 0x8a9488, mangrove: 0x559026, cherry: 0xefb0cd, azalea: 0x63802f,
  flowering_azalea: 0x8a7f55,
};

/** Wool, concrete, glass, beds: whatever the game dyes. */
export const DYES = {
  white: 0xe4e8e9, light_gray: 0x9a9a93, gray: 0x474d51, black: 0x1c1d22, brown: 0x744a2b,
  red: 0xa32c26, orange: 0xec7615, yellow: 0xf4c22e, lime: 0x72b51b, green: 0x556d1d,
  cyan: 0x168892, light_blue: 0x3fb0d9, blue: 0x373a9c, purple: 0x792caa, magenta: 0xbb46b1,
  pink: 0xec8fac,
};

/** Full blocks with a color of their own, by the texture they use. */
const BLOCKS_BY_TEXTURE = {
  SMOOTH: {
    clay: 0xa0a6b3, snow_block: 0xf6fbfb, powder_snow: 0xf6fbfb, ice: 0x9cbdf0,
    packed_ice: 0x8db4fa, blue_ice: 0x74a7fd, terracotta: 0x985e43, mushroom_stem: 0xcbc4b9,
    brown_mushroom_block: 0x957050, red_mushroom_block: 0xc82e2d, resin_block: 0xd95d18,
    slime_block: 0x6fc05b, honey_block: 0xfbb934,
  },
  GRAIN: {
    dirt: 0x866043, coarse_dirt: 0x77553b, rooted_dirt: 0x906749, mud: 0x3c393c,
    soul_sand: 0x513e33, soul_soil: 0x4b392e, moss_block: 0x596e2d, pale_moss_block: 0x6b7069,
    sculk: 0x0d1e24, packed_mud: 0x8e6b50, sponge: 0xc3c04b, sculk_catalyst: 0x1a3138,
    nether_wart_block: 0x720202, warped_wart_block: 0x167779, crimson_nylium: 0x821f1f,
    warped_nylium: 0x2b7265, dirt_path: 0x94793f, podzol: 0x5b3f18, mycelium: 0x6f6265,
    farmland: 0x51301a,
  },
  PLANKS: {
    barrel: 0x86643a, loom: 0xa48b68,
  },
  BARK: {
    deepslate: 0x505055, basalt: 0x4a494e, melon: 0x6f901e, pumpkin: 0xc4731a,
    carved_pumpkin: 0xc4731a, bone_block: 0xe1ddc9, cactus: 0x57802b, ancient_debris: 0x5f4038,
  },
  ROCK: {
    cobbled_deepslate: 0x4d4d52, cobblestone: 0x7b7b7b, mossy_cobblestone: 0x6d775b,
    bedrock: 0x505050, gravel: 0x837f7e, netherrack: 0x612626, blackstone: 0x2a2329,
    end_stone: 0xdbde9e, magma_block: 0x8e3f1f, prismarine: 0x639c97, raw_iron_block: 0xa68a6c,
    raw_copper_block: 0x9a6a4f, raw_gold_block: 0xddaa2f, suspicious_gravel: 0x817e7c,
  },
  LARGE_BRICKS: {
    stone_bricks: 0x7a7979, purpur_block: 0xa97da9, dark_prismarine: 0x335b4b,
  },
  BRICKS: {
    bricks: 0x966153, mud_bricks: 0x89684f, nether_bricks: 0x2c151a,
  },
  SAND: {
    sand: 0xdbcf9f, red_sand: 0xbe6621, suspicious_sand: 0xd9cc9b,
  },
  FRAMED: {
    sandstone: 0xd8cb98, red_sandstone: 0xb9611c, amethyst_block: 0x8561bf,
    quartz_block: 0xebe5de, crafting_table: 0x8f6a3d, furnace: 0x6e6e6e, blast_furnace: 0x5a5a60,
    smoker: 0x5d4f3a, smithing_table: 0x39343b, cartography_table: 0x67503a,
    fletching_table: 0xc4b27f, jukebox: 0x74503a, note_block: 0x5a3a2a, target: 0xe2a99e,
    tnt: 0xc3422b, bee_nest: 0xc99a4a, beehive: 0xb4905a, iron_block: 0xdcdcdc,
    gold_block: 0xf6d03d, diamond_block: 0x62ede4, emerald_block: 0x2acb57,
    lapis_block: 0x1e438c, redstone_block: 0xaf1805, copper_block: 0xc06b4f,
    exposed_copper: 0xa17d67, weathered_copper: 0x6c996e, oxidized_copper: 0x52a284,
    netherite_block: 0x423d3f, budding_amethyst: 0x8460bb, reinforced_deepslate: 0x66685f,
    dispenser: 0x6e6e6e, dropper: 0x6e6e6e, observer: 0x5f5f5f, piston: 0x9a8a68,
    sticky_piston: 0x9a8a68, piston_head: 0x9a8a68, vault: 0x3a4a52, trial_spawner: 0x35464f,
    crafter: 0x74706a, lodestone: 0x93959a, respawn_anchor: 0x271a3d, honeycomb_block: 0xe5941d,
    command_block: 0xb1866a,
  },
  BOOKS: {
    bookshelf: 0xb08d57,
  },
  STONE: {
    stone: 0x7e7e7f, granite: 0x99705c, diorite: 0xbdbdbe, andesite: 0x878988, tuff: 0x6b6d66,
    calcite: 0xdedfdb, obsidian: 0x120c1c, dripstone_block: 0x866b5c, coal_block: 0x101010,
    crying_obsidian: 0x210a3c, enchanting_table: 0x3a1a24, infested_stone: 0x7e7e7f,
  },
  HAY: {
    hay_block: 0xc4a12a, dried_kelp_block: 0x32381d,
  },
};

/** name -> [color, texture]. */
export const BLOCKS = Object.create(null);
for (const [texture, colors] of Object.entries(BLOCKS_BY_TEXTURE)) {
  for (const [name, color] of Object.entries(colors)) BLOCKS[name] = [color, TEXTURE[texture]];
}

export const ORES = {
  coal: 0x2b2b2b, iron: 0xd8af93, copper: 0xe0734d, gold: 0xfcee4b, redstone: 0xff2a2a,
  emerald: 0x17dd62, lapis: 0x2a5fd0, diamond: 0x4aedd9, quartz: 0xeae5de,
};

/** Full blocks that give light: [color, level]. */
export const LIGHTS = {
  glowstone: [0xf5cf85, 15], sea_lantern: [0xcfe3d8, 15], shroomlight: [0xf59a4a, 15],
  jack_o_lantern: [0xe08a22, 15], ochre_froglight: [0xf9efb4, 15],
  verdant_froglight: [0xe0f5dc, 15], pearlescent_froglight: [0xf3dfee, 15], lava: [0xe0641a, 15],
  redstone_lamp: [0x9a6238, 15], magma_block: [0x9e4a22, 3], beacon: [0x9fe6e0, 15],
};

export const FLOWERS = {
  dandelion: 0xffe03a, poppy: 0xe0302a, blue_orchid: 0x2abfff, allium: 0xc07aee,
  azure_bluet: 0xf2f5ea, red_tulip: 0xe0402a, orange_tulip: 0xf0902a, white_tulip: 0xf0f0f0,
  pink_tulip: 0xf0b0e0, oxeye_daisy: 0xf2f2ee, cornflower: 0x4a6ae8,
  lily_of_the_valley: 0xf8f8f8, sunflower: 0xf6c62a, lilac: 0xc89ac8, rose_bush: 0xd02a2a,
  peony: 0xe0b0dc, torchflower: 0xf0902a, brown_mushroom: 0xa07858, red_mushroom: 0xd83030,
  sweet_berry_bush: 0xb03040, closed_eyeblossom: 0x8a8a8a, open_eyeblossom: 0xf08a3a,
  wildflowers: 0xf3d850, pink_petals: 0xf3b0d8, cactus_flower: 0xe070a8,
};

export const PLANTS = {
  short_grass: 0x6fa03c, grass: 0x6fa03c, tall_grass: 0x6fa03c, fern: 0x5f9440,
  large_fern: 0x5f9440, dead_bush: 0x8a6632, bush: 0x6f9a3c, firefly_bush: 0x6f8a3c,
  short_dry_grass: 0xb09a58, tall_dry_grass: 0xb09a58, leaf_litter: 0x8a5a30,
  sugar_cane: 0x94c060, seagrass: 0x3a8a3a, tall_seagrass: 0x3a8a3a, kelp: 0x4a8a2a,
  kelp_plant: 0x4a8a2a, vine: 0x3f7f22, cave_vines: 0x5a7a2a, cave_vines_plant: 0x5a7a2a,
  hanging_roots: 0xa07858, spore_blossom: 0xd070b0, glow_lichen: 0x7a9a90, cobweb: 0xe8ecee,
  bamboo: 0x6f9a26, bamboo_sapling: 0x6f9a26, nether_sprouts: 0x159a86, crimson_roots: 0x8a1a2a,
  warped_roots: 0x159a86, pale_hanging_moss: 0x7a8078,
};

/** `a` with a share `t` of `b`. */
export function mix(a, b, t) {
  let out = 0;
  for (const shift of [16, 8, 0]) {
    const channel = ((a >> shift) & 255) * (1 - t) + ((b >> shift) & 255) * t;
    out |= Math.round(channel) << shift;
  }
  return out;
}

/** Color of the grass of each biome, by the first part of its name that matches. */
const BIOMES = [
  [/swamp/, 0x6a7039], [/badlands|savanna|desert/, 0xa8a24c],
  [/snowy|frozen|grove|jagged|ice/, 0x80b497],
  [/taiga|peak|slope|windswept|old_growth/, 0x80ac5c], [/jungle/, 0x59c93c],
  [/dark_forest/, 0x5d8a34], [/pale/, 0x778272], [/cherry|meadow/, 0x83bb6d],
  [/birch/, 0x88bb67], [/ocean|river|beach/, 0x8ab458], [/forest/, 0x79c05a],
];
const PLAIN_GRASS = 0x86b24f;
/** The tint of a chunk that does not say its biome. */
export const DEFAULT_TINT = 0x7aa83c;

const tints = new Map();

/** Tint of grass and leaves in a biome. */
export function biomeTint(biome) {
  let tint = tints.get(biome);
  if (tint === undefined) {
    const found = BIOMES.find(([pattern]) => pattern.test(biome));
    tint = mix(found ? found[1] : PLAIN_GRASS, 0x4f7a30, 0.5);
    tints.set(biome, tint);
  }
  return tint;
}
