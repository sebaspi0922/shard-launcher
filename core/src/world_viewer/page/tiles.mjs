// The tiles of the world: which ones exist, which ones are needed now and which ones can go.
//
// A world can have hundreds of region files. Only what is near the camera or in view is kept.

import { TILE } from './map.mjs';

const TILES_PER_REGION = 8;
const REGION = TILE * TILES_PER_REGION;
/** The blocks of a tile stay until it is this many times further than where they are asked for. */
const KEEP_BLOCKS = 1.7;
/** ms before a tile with a damaged chunk is read again, and how many times. */
const RETRY_AFTER = 3000;
const MAX_RETRIES = 3;

const STATE = { NONE: 0, ASKED: 1, READY: 2 };

class Tile {
  constructor(region, tx, tz) {
    this.region = region;
    this.tx = tx;
    this.tz = tz;
    /** What was asked of the workers: the map and the blocks. */
    this.states = { map: STATE.NONE, mesh: STATE.NONE };
    this.heights = null;
    this.mesh = null;
    /** How much of its blocks was drawn in the last frame, 0 to 1. */
    this.shown = 0;
    /** When each one came damaged: how many times it was read again, and when it is next. */
    this.retries = { map: 0, mesh: 0 };
    this.retryAt = { map: Infinity, mesh: Infinity };
  }
}

class Region {
  /** `present` has a bit per tile, in hexadecimal. */
  constructor(rx, rz, present) {
    this.rx = rx;
    this.rz = rz;
    this.present = present;
    this.tiles = null;
    this.map = null;
    this.wantedAt = 0;
  }

  /** Where it has tiles: [[tx, tz], …]. */
  places() {
    const bits = BigInt(`0x${this.present}`);
    const out = [];
    for (let i = 0; i < TILES_PER_REGION * TILES_PER_REGION; i++) {
      if (!((bits >> BigInt(i)) & 1n)) continue;
      const tx = this.rx * TILES_PER_REGION + (i % TILES_PER_REGION);
      const tz = this.rz * TILES_PER_REGION + Math.floor(i / TILES_PER_REGION);
      out.push([tx, tz]);
    }
    return out;
  }

  /** Its tiles, made the first time that they are needed. */
  open() {
    this.tiles ??= this.places().map(([tx, tz]) => new Tile(this, tx, tz));
    return this.tiles;
  }
}

export class Tiles {
  static RETRY_AFTER = RETRY_AFTER;

  /** `index` is [[rx, rz, tiles], …]; `maxRegions`, how many regions stay out of view. */
  constructor(index, renderer, maxRegions) {
    this.renderer = renderer;
    this.maxRegions = maxRegions;
    this.regions = new Map();
    for (const [rx, rz, present] of index) {
      this.regions.set(`${rx},${rz}`, new Region(rx, rz, present));
    }
    /** Tiles with blocks. */
    this.detailed = new Set();
    /** Whether some tile had something to draw. */
    this.foundSomething = false;
  }

  find(tx, tz) {
    const region = this.regions.get(`${tx >> 3},${tz >> 3}`);
    return region?.tiles?.find((tile) => tile.tx === tx && tile.tz === tz);
  }

  /** Middle of the tile closest to a point, or null if there is none. */
  nearest(x, z) {
    let best = null;
    let shortest = Infinity;
    for (const region of this.regions.values()) {
      for (const [tx, tz] of region.places()) {
        const middle = [(tx + 0.5) * TILE, (tz + 0.5) * TILE];
        const distance = Math.hypot(middle[0] - x, middle[1] - z);
        if (distance < shortest) [best, shortest] = [middle, distance];
      }
    }
    return best;
  }

  /** Height of the ground, or null if it is not known. */
  heightAt(x, z) {
    const [bx, bz] = [Math.floor(x), Math.floor(z)];
    const heights = this.find(Math.floor(bx / TILE), Math.floor(bz / TILE))?.heights;
    if (!heights) return null;
    const height = heights[(bz & (TILE - 1)) * TILE + (bx & (TILE - 1))];
    return height < -900 ? null : height + 1;
  }

  /** Tiles in view with something to draw, from near to far. */
  visible(camera, now) {
    const out = [];
    for (const region of this.regions.values()) {
      if (!region.map && !region.tiles) continue;
      if (!camera.sees(region.rx * REGION, region.rz * REGION, REGION)) continue;
      region.wantedAt = now;
      for (const tile of region.open()) {
        if (!tile.heights && !tile.mesh) continue;
        const [x, z] = [tile.tx * TILE, tile.tz * TILE];
        if (!camera.sees(x, z, TILE)) continue;
        const distance = Math.hypot(x - camera.eye[0] + TILE / 2, z - camera.eye[2] + TILE / 2);
        out.push({ distance, tile });
      }
    }
    return out.sort((a, b) => a.distance - b.distance);
  }

  /**
   * What is missing, from the most to the least urgent: first the blocks nearby, then the map of
   * what is in view. `radius` is how far the blocks reach.
   */
  missing(camera, radius, now) {
    const withBlocks = camera.relief > 0.03;
    const [cx, cz] = [camera.x / TILE - 0.5, camera.z / TILE - 0.5];
    const reach = radius / TILE;
    const jobs = [];
    for (const region of this.regions.values()) {
      if (!this.isNeeded(region, camera, radius)) continue;
      region.wantedAt = now;
      for (const tile of region.open()) {
        const distance = Math.hypot(tile.tx - cx, tile.tz - cz);
        const { map, mesh } = tile.states;
        const again = { map: tile.retryAt.map <= now, mesh: tile.retryAt.mesh <= now };
        if (withBlocks && distance < reach && (mesh === STATE.NONE || again.mesh)) {
          jobs.push({ priority: distance, tile, task: 'mesh', fresh: again.mesh });
        }
        const inView = distance < reach || this.isInView(tile, camera);
        if ((map === STATE.NONE || again.map) && inView) {
          const priority = distance + (withBlocks ? 1.2 : 0);
          jobs.push({ priority, tile, task: 'map', fresh: again.map });
        }
      }
    }
    return jobs.sort((a, b) => a.priority - b.priority);
  }

  /** Whether a region has something in view, before the fog, or is right around the camera. */
  isNeeded(region, camera, radius) {
    const [x, z] = [region.rx * REGION, region.rz * REGION];
    const dx = Math.max(x - camera.x, camera.x - x - REGION, 0);
    const dz = Math.max(z - camera.z, camera.z - z - REGION, 0);
    if (Math.hypot(dx, dz) < radius) return true;
    if (Math.hypot(dx, dz) > camera.fogDistance + camera.distance) return false;
    return camera.sees(x - TILE, z - TILE, REGION + 2 * TILE);
  }

  /** The same for a tile, with one more around it so that moving does not show a gap. */
  isInView(tile, camera) {
    return camera.sees((tile.tx - 1) * TILE, (tile.tz - 1) * TILE, 3 * TILE);
  }

  asked({ tile, task }) {
    tile.states[task] = STATE.ASKED;
    tile.retryAt[task] = Infinity;
  }

  /** What a worker made of a tile. */
  receive({ task, tx, tz, result, damaged }, now) {
    const tile = this.find(tx, tz);
    // It was let go in the meantime.
    if (!tile || tile.states[task] === STATE.NONE) return;
    tile.states[task] = STATE.READY;
    if (damaged && tile.retries[task] < MAX_RETRIES) {
      tile.retries[task]++;
      tile.retryAt[task] = now + RETRY_AFTER;
    }
    if (!result) return;
    this.foundSomething = true;
    if (task === 'map') this.putMap(tile, result);
    else this.putMesh(tile, result, now);
  }

  putMap(tile, map) {
    tile.region.map ??= this.renderer.createRegionMap();
    tile.heights = map.heights;
    const [x, z] = [(tile.tx & 7) * TILE, (tile.tz & 7) * TILE];
    this.renderer.putTile(tile.region.map, x, z, map);
  }

  putMesh(tile, { solid, water, minY, maxY }, now) {
    const since = tile.mesh?.since ?? now;
    this.dropMesh(tile);
    tile.mesh = {
      solid: this.renderer.uploadMesh(solid),
      water: this.renderer.uploadMesh(water),
      minY,
      maxY,
      since,
    };
    this.detailed.add(tile);
    this.renderer.shadowsStale = true;
  }

  dropMesh(tile) {
    if (!tile.mesh) return;
    this.renderer.deleteMesh(tile.mesh.solid);
    this.renderer.deleteMesh(tile.mesh.water);
    tile.mesh = null;
    this.detailed.delete(tile);
  }

  /** Lets go of the blocks far from the camera and of the maps that were seen longest ago. */
  release(camera, radius, now) {
    const furthest = (radius / TILE) * KEEP_BLOCKS;
    const [cx, cz] = [camera.x / TILE - 0.5, camera.z / TILE - 0.5];
    for (const tile of this.detailed) {
      if (Math.hypot(tile.tx - cx, tile.tz - cz) <= furthest) continue;
      this.dropMesh(tile);
      tile.states.mesh = STATE.NONE;
    }
    const unseen = [];
    for (const region of this.regions.values()) {
      if (!region.tiles || region.wantedAt === now) continue;
      if (region.map) unseen.push(region);
      else this.close(region);
    }
    unseen.sort((a, b) => b.wantedAt - a.wantedAt);
    for (const region of unseen.slice(this.maxRegions)) this.close(region);
  }

  close(region) {
    for (const tile of region.tiles) this.dropMesh(tile);
    if (region.map) this.renderer.deleteRegionMap(region.map);
    region.map = null;
    region.tiles = null;
  }
}
