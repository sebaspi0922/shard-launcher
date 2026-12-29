// Where the world is looked at from. From afar it looks straight down and the world is a flat map;
// as it gets closer it tilts and the world gets its relief.

import {
  boxInView, clamp, lerp, lookAlong, multiply, normalize, perspective, smoothstep, transform,
  transpose,
} from './matrices.mjs';

export const SEA_LEVEL = 62;
const NEAREST = 7;
const FURTHEST = 1500;
const LOWEST_TILT = 0.12;
const HIGHEST_TILT = 1.5;
/** Room between the eye and the ground. */
const CLEARANCE = 2.5;
const TURN = 2 * Math.PI;

export class Camera {
  constructor(canvas) {
    this.canvas = canvas;
    // The point it looks at, how far it is from it, and the angles: `tilt` over the horizon.
    this.x = 0;
    this.y = 70;
    this.z = 0;
    this.distance = 120;
    this.heading = 0.7;
    this.tilt = 0.62;
    this.eye = [0, 0, 0];
    /** 0 the flat map, 1 the world in 3D. */
    this.relief = 1;
  }

  get width() { return this.canvas.clientWidth; }

  get height() { return this.canvas.clientHeight; }

  /** How far the fog closes. */
  get fogDistance() { return Math.max(900, this.distance * 5); }

  /** Height at which `y` is drawn: the map flattens it all to the level of the sea. */
  flattened(y) { return lerp(SEA_LEVEL, y, this.relief); }

  /** Works out the view. `heightAt(x, z)` keeps the eye out of the ground. */
  update(heightAt) {
    this.relief = Math.max(0.004, 1 - smoothstep(300, 560, this.distance));
    const fromAbove = smoothstep(330, 620, this.distance);
    const tilt = lerp(this.tilt, Math.PI / 2 - 0.0008, fromAbove);
    const y = this.flattened(this.y);
    const level = Math.cos(tilt);
    const [east, south] = [Math.sin(this.heading), -Math.cos(this.heading)];
    let direction = [east * level, -Math.sin(tilt), south * level];
    this.eye = [this.x, y, this.z].map((part, i) => part - direction[i] * this.distance);
    if (this.relief > 0.5) {
      const ground = heightAt(this.eye[0], this.eye[2]);
      if (ground !== null && this.eye[1] < ground + CLEARANCE) {
        this.eye[1] = ground + CLEARANCE;
        direction = normalize([this.x, y, this.z].map((part, i) => part - this.eye[i]));
      }
    }
    const fieldOfView = this.width < this.height ? 0.95 : 0.78;
    const near = Math.max(0.15, this.distance * 0.02);
    const lens = perspective(
      fieldOfView, this.width / this.height, near, this.distance * 3 + 2600,
    );
    const rotation = lookAlong(direction, [east, 1e-3, south]);
    this.view = multiply(lens.matrix, rotation);
    this.inverseView = multiply(transpose(rotation), lens.inverse);
  }

  /** Point of the world under a pixel, at the height that the camera looks at. */
  ground(px, py) {
    const x = (px / this.width) * 2 - 1;
    const y = 1 - (py / this.height) * 2;
    const [near, far] = [-1, 1].map((z) => {
      const p = transform(this.inverseView, [x, y, z]);
      return [p[0] / p[3], p[1] / p[3], p[2] / p[3]];
    });
    const ray = normalize(far.map((part, i) => part - near[i]));
    const most = this.distance * 3;
    const drop = this.flattened(this.y) - this.eye[1];
    const length = ray[1] < -0.02 ? clamp(drop / ray[1], 0, most) : most;
    return [this.eye[0] + ray[0] * length, this.eye[2] + ray[2] * length];
  }

  /** Pixel where a point of the world is seen, or null if it is behind. */
  project(x, y, z) {
    const relative = [x - this.eye[0], this.flattened(y) - this.eye[1], z - this.eye[2]];
    const p = transform(this.view, relative);
    if (p[3] <= 0) return null;
    return [((p[0] / p[3] + 1) / 2) * this.width, ((1 - p[1] / p[3]) / 2) * this.height];
  }

  /** Whether a square of the world, of any height, is in view. */
  sees(x, z, side) {
    const left = x - this.eye[0];
    const front = z - this.eye[2];
    return boxInView(
      this.view,
      [left, -70 - this.eye[1], front],
      [left + side, 320 - this.eye[1], front + side],
    );
  }

  /** Drags the world from a pixel to another. */
  drag(fromX, fromY, toX, toY) {
    const from = this.ground(fromX, fromY);
    const to = this.ground(toX, toY);
    this.x += from[0] - to[0];
    this.z += from[1] - to[1];
  }

  /** Gets closer (`factor` under 1) or further, keeping what is under the pixel in its place. */
  zoom(factor, px, py) {
    const [x, z] = this.ground(px, py);
    const distance = clamp(this.distance * factor, NEAREST, FURTHEST);
    const moved = 1 - distance / this.distance;
    this.x += (x - this.x) * moved;
    this.z += (z - this.z) * moved;
    this.distance = distance;
  }

  orbit(turn, tilt) {
    this.heading += turn;
    this.tilt = clamp(this.tilt + tilt, LOWEST_TILT, HIGHEST_TILT);
  }

  /** Moves over the ground, in steps that grow with the distance. */
  walk(forward, sideways) {
    const [sin, cos] = [Math.sin(this.heading), Math.cos(this.heading)];
    this.x += (sin * forward + cos * sideways) * this.distance;
    this.z += (sin * sideways - cos * forward) * this.distance;
  }

  /** The heading closest to this one that has the north up. */
  get nearestNorth() { return Math.round(this.heading / TURN) * TURN; }

  /** `distance` within what is allowed. */
  static reach(distance) { return clamp(distance, NEAREST, FURTHEST); }
}
