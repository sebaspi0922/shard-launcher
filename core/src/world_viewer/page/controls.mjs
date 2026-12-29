// Moving around: with the mouse, with the fingers or with the keyboard, the way a map does.

import { clamp } from './matrices.mjs';

/** Radians per pixel. */
const TURN = 0.006;
const TILT = 0.005;
const KEYS = new Set('wasdqe+-');

export class Controls {
  /** `onMove` hears that the person moved the camera; `onApproach(x, z)`, a double click. */
  constructor(canvas, camera, { onMove, onApproach }) {
    this.camera = camera;
    this.onMove = onMove;
    /** Fingers on the screen, or the mouse: where each one is. */
    this.pointers = new Map();
    this.keys = new Set();
    canvas.addEventListener('pointerdown', (event) => {
      canvas.setPointerCapture(event.pointerId);
      this.pointers.set(event.pointerId, [event.offsetX, event.offsetY]);
      onMove();
    });
    canvas.addEventListener('pointermove', (event) => this.pointerMoved(event));
    for (const name of ['pointerup', 'pointercancel']) {
      canvas.addEventListener(name, (event) => this.pointers.delete(event.pointerId));
    }
    canvas.addEventListener('wheel', (event) => this.wheelTurned(event), { passive: false });
    canvas.addEventListener('contextmenu', (event) => event.preventDefault());
    canvas.addEventListener('dblclick', (event) => {
      onApproach(...camera.ground(event.offsetX, event.offsetY));
    });
    addEventListener('keydown', (event) => this.keyPressed(event));
    addEventListener('keyup', (event) => this.keys.delete(event.key.toLowerCase()));
    addEventListener('blur', () => this.keys.clear());
  }

  pointerMoved(event) {
    const { camera, pointers } = this;
    const from = pointers.get(event.pointerId);
    if (!from) return;
    const to = [event.offsetX, event.offsetY];
    const other = [...pointers].find(([id]) => id !== event.pointerId)?.[1];
    if (other) this.pinch(from, to, other);
    else if (event.buttons & 6 || event.shiftKey || event.ctrlKey) {
      camera.orbit((to[0] - from[0]) * TURN, (to[1] - from[1]) * TILT);
    } else camera.drag(...from, ...to);
    pointers.set(event.pointerId, to);
    this.onMove();
  }

  /** A finger went `from` one place `to` another while the `other` one was still. */
  pinch(from, to, other) {
    const before = [from[0] - other[0], from[1] - other[1]];
    const after = [to[0] - other[0], to[1] - other[1]];
    const [apartBefore, apartAfter] = [Math.hypot(...before), Math.hypot(...after)];
    let turn = 0;
    if (apartBefore > 10 && apartAfter > 10) {
      const middle = [(to[0] + other[0]) / 2, (to[1] + other[1]) / 2];
      this.camera.zoom(apartBefore / apartAfter, ...middle);
      turn = Math.atan2(before[1], before[0]) - Math.atan2(after[1], after[0]);
    }
    const raised = (to[1] - from[1]) / 2;
    this.camera.orbit(Math.abs(turn) < 1 ? turn : 0, raised * 0.008);
  }

  wheelTurned(event) {
    event.preventDefault();
    const turned = clamp(event.deltaY * (event.deltaMode ? 24 : 1), -240, 240);
    // Browsers tell a pinch on the touchpad as the wheel with Ctrl.
    const factor = Math.exp(turned * (event.ctrlKey ? 0.008 : 0.0016));
    this.camera.zoom(factor, event.offsetX, event.offsetY);
    this.onMove();
  }

  keyPressed(event) {
    if (event.target.tagName === 'INPUT' || event.metaKey || event.ctrlKey || event.altKey) return;
    const key = event.key.toLowerCase();
    const isArrow = key.startsWith('arrow');
    if (!isArrow && !KEYS.has(key)) return;
    if (isArrow) event.preventDefault();
    this.keys.add(key);
    this.onMove();
  }

  /** Moves the camera with the keys that are down. Says whether there were any. */
  step(seconds) {
    if (!this.keys.size) return false;
    const { camera } = this;
    const down = (...names) => (names.some((name) => this.keys.has(name)) ? 1 : 0);
    const speed = 0.9 * seconds;
    camera.walk(
      (down('w', 'arrowup') - down('s', 'arrowdown')) * speed,
      (down('d', 'arrowright') - down('a', 'arrowleft')) * speed,
    );
    camera.heading += (down('e') - down('q')) * seconds * 1.4;
    const closer = Math.exp((down('-') - down('+')) * seconds * 1.5);
    camera.distance = camera.constructor.reach(camera.distance * closer);
    return true;
  }
}
