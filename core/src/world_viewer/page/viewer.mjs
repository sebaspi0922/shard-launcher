// The world on the screen: moves the camera, asks for what is missing and draws when there is
// something new to see.

import { Camera } from './camera.mjs';
import { Controls } from './controls.mjs';
import { clamp, lerp, smoothstep } from './matrices.mjs';
import { Renderer } from './renderer.mjs';
import { Tiles } from './tiles.mjs';
import { Workers } from './workers.mjs';

/** Closer than this to any part of the world, the camera opens where it was asked to. */
const TOO_FAR = 400;
/** ms between two looks at what is missing. */
const PLAN_EVERY = 150;
/** Blocks over the player from which they count as under the ground. */
const UNDERGROUND = 5;
const MOVED = ['x', 'y', 'z', 'heading', 'tilt'];

export class Viewer {
  /**
   * `world` is what Shard says of it. `on.frame(viewer)` hears of every frame, `on.trouble()` that
   * a file could not be read and `on.failure()` that the browser can't run this.
   */
  constructor(canvas, gl, world, on) {
    const coarse = matchMedia('(pointer: coarse)').matches;
    this.still = matchMedia('(prefers-reduced-motion: reduce)').matches;
    this.on = on;
    this.player = world.player;
    this.coarse = coarse;
    this.night = 0;
    this.spinning = false;
    /** How far the blocks reach; further away there is only the terrain. */
    this.radius = coarse ? 128 : 224;
    this.renderer = new Renderer(canvas, gl, { coarse, still: this.still });
    this.tiles = new Tiles(world.regions, this.renderer, coarse ? 12 : 24);
    this.camera = new Camera(canvas);
    this.controls = new Controls(canvas, this.camera, {
      onMove: () => this.taken(),
      onApproach: (x, z) => this.goTo({ x, z, distance: this.camera.distance * 0.4 }, 500),
    });
    const cores = navigator.hardwareConcurrency || 4;
    this.workers = new Workers(
      clamp(cores - 1, 2, coarse ? 3 : 4), (answer) => this.receive(answer), on.failure,
    );
    this.home = this.findHome(world);
    Object.assign(this.camera, this.home);
    this.flight = null;
    this.isWaterMoving = false;
    this.slowFrames = 0;
    this.lastFrame = 0;
    this.lastPlan = -Infinity;
    this.answers = 0;
    /** 0 to 1, how much of the first view is there. */
    this.progress = 0;
    this.scheduled = false;
    for (const name of ['resize', 'focus']) addEventListener(name, () => this.wake());
    document.addEventListener('visibilitychange', () => this.wake());
  }

  /** Where the player was left, or where the world begins. */
  findHome({ player, spawn, regions }) {
    const [x, y, z] = player ? [player.x, player.y, player.z] : spawn;
    const nearest = this.tiles.nearest(x, z);
    if (regions.length && Math.hypot(nearest[0] - x, nearest[1] - z) > TOO_FAR) {
      return { x: nearest[0], y: y + 1, z: nearest[1] };
    }
    return { x, y: y + 1, z };
  }

  // ---------- Moving ----------

  /** From high above down to where the player is. */
  arrive() {
    Object.assign(this.camera, { distance: 900, heading: -0.62, tilt: 0.4 });
    this.goTo({ y: this.home.y + 9, distance: this.coarse ? 118 : 104, tilt: 0.33 }, 3400);
  }

  goHome() {
    this.spinning = false;
    this.goTo({ ...this.home, distance: this.coarse ? 74 : 62, tilt: 0.4 });
  }

  goToMap() {
    const { distance, nearestNorth } = this.camera;
    this.goTo({ distance: clamp(distance, 760, 1100), heading: nearestNorth });
  }

  goTo3d() { this.goTo({ distance: 90, tilt: 0.6 }); }

  faceNorth() { this.goTo({ heading: this.camera.nearestNorth }, 500); }

  toggleSpin() {
    this.spinning = !this.spinning;
    if (this.spinning && this.camera.distance > 300) this.goTo({ distance: 110, tilt: 0.5 });
    this.wake();
  }

  setNight(night) {
    this.night = night;
    this.wake();
  }

  /** Takes the camera to a place, with a flight unless the person prefers less motion. */
  goTo(place, duration = 1100) {
    const to = { ...place };
    if (to.distance) to.distance = Camera.reach(to.distance);
    if (this.still) {
      Object.assign(this.camera, to);
      this.flight = null;
    } else {
      const { x, y, z, distance, heading, tilt } = this.camera;
      const from = { x, y, z, distance, heading, tilt };
      this.flight = { from, to: { ...from, ...to }, start: performance.now(), duration };
    }
    this.wake();
  }

  /** The person took the camera. */
  taken() {
    this.flight = null;
    if (this.controls.pointers.size) this.spinning = false;
    this.wake();
  }

  fly(now) {
    if (!this.flight) return false;
    const { from, to, start, duration } = this.flight;
    const done = clamp((now - start) / duration, 0, 1);
    const eased = smoothstep(0, 1, done);
    for (const name of MOVED) this.camera[name] = lerp(from[name], to[name], eased);
    const [near, far] = [Math.log(from.distance), Math.log(to.distance)];
    this.camera.distance = Math.exp(lerp(near, far, eased));
    if (done >= 1) this.flight = null;
    return true;
  }

  /** Follows the ground up and down. Says whether it is still getting there. */
  followGround(seconds) {
    const { camera, home } = this;
    const ground = this.tiles.heightAt(camera.x, camera.z);
    if (ground === null || this.flight) return false;
    // At home it looks at the player, that may be inside a house.
    const atHome = ground < home.y + 5 && Math.hypot(camera.x - home.x, camera.z - home.z) < 4;
    const wanted = atHome ? home.y + clamp(camera.distance * 0.1, 0, 9) : ground + 2;
    const y = lerp(camera.y, wanted, 1 - Math.exp(-seconds * 5));
    if (Math.abs(y - camera.y) <= 0.01) return false;
    camera.y = y;
    return true;
  }

  // ---------- Loading ----------

  receive(answer) {
    const now = performance.now();
    this.answers++;
    this.tiles.receive(answer, now);
    if (answer.error) this.on.trouble();
    if (answer.damaged) setTimeout(() => this.wake(), Tiles.RETRY_AFTER);
    this.plan(now);
    this.wake();
  }

  /** Lets go of what is far and asks for what is missing. */
  plan(now) {
    this.lastPlan = now;
    const jobs = this.tiles.missing(this.camera, this.radius, now);
    this.workers.assign(jobs, (job) => this.tiles.asked(job));
    this.tiles.release(this.camera, this.radius, now);
    const pending = jobs.length + this.workers.pending;
    const done = pending ? this.answers / (this.answers + pending) : 1;
    this.progress = Math.max(this.progress, done);
  }

  // ---------- Drawing ----------

  /** Asks for a frame. Without this, nothing is drawn. */
  wake() {
    if (this.scheduled) return;
    this.scheduled = true;
    requestAnimationFrame((now) => this.frame(now));
  }

  frame(now) {
    this.scheduled = false;
    const elapsed = now - this.lastFrame;
    this.lastFrame = now;
    const seconds = Math.min(0.1, elapsed / 1000);
    const { camera } = this;
    let moving = this.fly(now);
    if (this.controls.step(seconds)) moving = true;
    if (this.spinning) {
      camera.heading += seconds * 0.22;
      moving = true;
    }
    if (this.followGround(seconds)) moving = true;
    camera.update((x, z) => this.tiles.heightAt(x, z));
    if (now - this.lastPlan > PLAN_EVERY) this.plan(now);
    const { changing, hasWater } = this.renderer.draw(this.scene(now), now);
    this.keepUp(elapsed);
    this.on.frame(this);
    const waves = hasWater && !this.still && camera.relief > 0.3 && document.hasFocus();
    if (moving || changing || waves) this.wake();
    else this.settle();
  }

  /** The camera stopped: a last look at what is missing, now that nothing else will ask. */
  settle() {
    clearTimeout(this.settling);
    this.settling = setTimeout(() => this.plan(performance.now()), PLAN_EVERY);
  }

  scene(now) {
    const { camera, night, player } = this;
    return {
      camera, night, player, visible: this.tiles.visible(camera, now), meshes: this.tiles.detailed,
    };
  }

  /** Draws less when the computer can't keep up. */
  keepUp(elapsed) {
    const { renderer } = this;
    const slow = elapsed > 30 && elapsed < 400;
    this.slowFrames = slow ? this.slowFrames + 1 : Math.max(0, this.slowFrames - 0.5);
    if (this.slowFrames <= 45) return;
    this.slowFrames = 0;
    if (renderer.scale > 1) renderer.scale = Math.max(1, renderer.scale * 0.75);
    else if (renderer.withShadows) renderer.withShadows = false;
    else if (this.radius > 100) this.radius = 96;
    else if (renderer.scale > 0.7) renderer.scale = 0.7;
  }

  /** Where the sign of the player goes, and how many blocks under the ground they are. */
  sign() {
    if (!this.player || this.camera.distance < 12) return null;
    const { x, y, z } = this.player;
    const ground = this.tiles.heightAt(x, z);
    const below = ground !== null && ground > y + UNDERGROUND ? Math.round(ground - y) : 0;
    const place = this.camera.project(x, below ? ground + 0.5 : y + 2.3, z);
    return place && { place, below };
  }
}
