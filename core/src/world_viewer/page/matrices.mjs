// The little algebra that the view needs. Matrices are 4x4, by columns, as WebGL wants them.

export const clamp = (value, least, most) => Math.max(least, Math.min(most, value));
export const lerp = (a, b, t) => a + (b - a) * t;

/** 0 before `from`, 1 after `to` and a soft curve in between. */
export function smoothstep(from, to, value) {
  const t = clamp((value - from) / (to - from), 0, 1);
  return t * t * (3 - 2 * t);
}

export function normalize(v) {
  const length = Math.hypot(...v) || 1;
  return v.map((part) => part / length);
}

function cross(a, b) {
  return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
}

export function multiply(a, b) {
  const out = new Float32Array(16);
  for (let column = 0; column < 4; column++) {
    for (let row = 0; row < 4; row++) {
      let sum = 0;
      for (let i = 0; i < 4; i++) sum += a[4 * i + row] * b[4 * column + i];
      out[4 * column + row] = sum;
    }
  }
  return out;
}

/** Perspective and its inverse. */
export function perspective(fieldOfView, aspect, near, far) {
  const zoom = 1 / Math.tan(fieldOfView / 2);
  const a = (far + near) / (near - far);
  const b = (2 * far * near) / (near - far);
  const matrix = new Float32Array([zoom / aspect, 0, 0, 0, 0, zoom, 0, 0, 0, 0, a, -1, 0, 0, b, 0]);
  const inverse = new Float32Array([
    aspect / zoom, 0, 0, 0, 0, 1 / zoom, 0, 0, 0, 0, 0, 1 / b, 0, 0, -1, a / b,
  ]);
  return { matrix, inverse };
}

/** Rotation that looks along `direction`. The eye is always at the origin. */
export function lookAlong(direction, up) {
  const z = normalize(direction.map((part) => -part));
  const x = normalize(cross(up, z));
  const y = cross(z, x);
  return new Float32Array([
    x[0], y[0], z[0], 0, x[1], y[1], z[1], 0, x[2], y[2], z[2], 0, 0, 0, 0, 1,
  ]);
}

export function transpose(m) {
  return Float32Array.from(m, (_, i) => m[(i % 4) * 4 + Math.floor(i / 4)]);
}

/** `m` applied to a point: [x, y, z, w]. */
export function transform(m, [x, y, z]) {
  return [0, 1, 2, 3].map((i) => m[i] * x + m[4 + i] * y + m[8 + i] * z + m[12 + i]);
}

/** Whether a box can be seen with the view `m`. The far plane does not count. */
export function boxInView(m, [x0, y0, z0], [x1, y1, z1]) {
  for (let plane = 0; plane < 5; plane++) {
    const axis = plane >> 1;
    const sign = plane & 1 ? -1 : 1;
    const a = m[3] + sign * m[axis];
    const b = m[7] + sign * m[4 + axis];
    const c = m[11] + sign * m[8 + axis];
    const d = m[15] + sign * m[12 + axis];
    const furthest = a * (a > 0 ? x1 : x0) + b * (b > 0 ? y1 : y0) + c * (c > 0 ? z1 : z0) + d;
    if (furthest < 0) return false;
  }
  return true;
}
