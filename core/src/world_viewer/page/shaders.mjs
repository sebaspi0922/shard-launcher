// The programs that run in the graphics card. Colors come in sRGB, are lit squared and go back
// with a square root.

import { TILE } from './map.mjs';
import { SEA_LEVEL } from './camera.mjs';
import { TEXTURE } from './palette.mjs';

/** Side of the shadow map in pixels. */
export const SHADOW_SIDE = 2048;

const HEADER = `#version 300 es
precision highp float; precision highp int;`;

const LIGHT = `
uniform float uNight, uFar, uHasShadow;
uniform vec3 uSun, uFog;
uniform highp sampler2DShadow uShadow;

float sunlight(vec3 s) {
  if (uHasShadow < .5) return 1.;
  if (any(lessThan(s, vec3(.01))) || any(greaterThan(s, vec3(.99)))) return 1.;
  float t = 1. / ${SHADOW_SIDE}., lit = 0.;
  lit += texture(uShadow, s + vec3(-t, -t * .4, 0));
  lit += texture(uShadow, s + vec3(t, t * .4, 0));
  lit += texture(uShadow, s + vec3(t * .4, -t, 0));
  lit += texture(uShadow, s + vec3(-t * .4, t, 0));
  vec2 edge = smoothstep(.0, .08, min(s.xy, 1. - s.xy));
  return mix(1., lit * .25, edge.x * edge.y);
}

vec3 illuminate(vec3 color, vec3 n, float sky, float lamp, float own, float sun) {
  float day = 1. - uNight;
  float ambient = pow(sky, 1.5) * (.62 + .16 * n.y + .05 * abs(n.x));
  float direct = max(dot(n, uSun), 0.) * smoothstep(.55, .95, sky) * sun;
  vec3 light = mix(vec3(.17, .21, .36), vec3(.86, .93, 1.04), day) * ambient
    + mix(vec3(.12, .14, .22), vec3(.86, .78, .62), day) * direct;
  light += vec3(1., .66, .34) * pow(lamp, 1.7) * mix(.28, 1.25, uNight) + vec3(.03);
  return color * max(light, vec3(own) * 1.05);
}

vec3 fogged(vec3 color, float distance) {
  return mix(color, uFog, smoothstep(uFar * .45, uFar, distance));
}`;

const BLOCK_VERTEX = `${HEADER}
layout(location = 0) in vec3 aPosition;
layout(location = 1) in uvec2 aLook;
layout(location = 2) in vec4 aColor;
layout(location = 3) in vec4 aLight;
uniform mat4 uView, uShadowView;
uniform vec3 uOrigin;
uniform float uRelief, uShadowPass;
uniform vec2 uTurn;
out vec2 vUv;
flat out uint vTexture;
flat out uint vAccent;
out vec4 vColor;
out vec4 vLight;
out vec3 vFromEye;
out vec3 vBlock;
flat out vec3 vNormal;
out vec3 vShadow;
const vec3 NORMALS[8] = vec3[8](vec3(1, 0, 0), vec3(-1, 0, 0), vec3(0, 1, 0), vec3(0, -1, 0),
  vec3(0, 0, 1), vec3(0, 0, -1), vec3(0, 1, 0), vec3(0, 1, 0));
void main() {
  vec3 p = aPosition / 16.;
  uint face = aLook.y & 7u;
  vNormal = NORMALS[face];
  vUv = face < 2u ? p.zy : face < 4u ? p.xz : face < 6u ? p.xy
    : vec2(float(gl_VertexID & 1), float((gl_VertexID >> 1) & 1));
  if ((aLook.y & 8u) != 0u) vUv = vUv.yx;
  vTexture = aLook.x;
  vAccent = aLook.y >> 4;
  vColor = aColor;
  vLight = aLight;
  vBlock = p - vNormal * .01;
  p.xz = mat2(uTurn.x, uTurn.y, -uTurn.y, uTurn.x) * p.xz;
  p.y = mix(${SEA_LEVEL}., p.y, uRelief);
  vFromEye = p + uOrigin;
  vec4 s = uShadowView * vec4(vFromEye + vNormal * .06, 1.);
  vShadow = s.xyz * .5 + .5;
  vShadow.z -= .0006;
  gl_Position = uShadowPass > .5 ? uShadowView * vec4(vFromEye, 1.) : uView * vec4(vFromEye, 1.);
}`;

const BLOCK_INPUTS = `
in vec2 vUv;
flat in uint vTexture;
flat in uint vAccent;
in vec4 vColor;
in vec4 vLight;
in vec3 vFromEye;
in vec3 vBlock;
flat in vec3 vNormal;
in vec3 vShadow;
uniform float uFade;
out vec4 color;`;

const BLOCK_FRAGMENT = `${HEADER}
precision highp sampler2DArray;
${BLOCK_INPUTS}
uniform sampler2DArray uTextures;
uniform float uShadowPass;
${LIGHT}
float noise(vec3 p) {
  p = fract(p * .3183099 + .1) * 17.;
  return fract(p.x * p.y * p.z * (p.x + p.y + p.z));
}
float dither(vec2 p) {
  ivec2 q = ivec2(p) & 3;
  int m[16] = int[16](0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5);
  return (float(m[q.y * 4 + q.x]) + .5) / 16.;
}
vec3 secondColor() {
  if (vTexture == ${TEXTURE.ORE}u) {
    return vAccent == 1u ? vec3(.08, .08, .09) : vAccent == 2u ? vec3(.13, .02, .02)
      : vec3(.2, .2, .205);
  }
  if (vTexture == ${TEXTURE.FLOWER}u) return vec3(.1, .27, .05);
  if (vTexture == ${TEXTURE.BOOKS}u) {
    return (.5 + .5 * cos(6.28 * (floor(vUv.x * 16.) * .37 + vec3(0, .33, .67)))) * .35;
  }
  return vec3(.24, .128, .057);
}
void main() {
  vec4 texel = texture(uTextures, vec3(vUv, float(vTexture)));
  if (texel.a < .42) discard;
  if (uFade < 1. && dither(gl_FragCoord.xy) > uFade) discard;
  if (uShadowPass > .5) { color = vec4(1); return; }
  vec3 c = vColor.rgb * vColor.rgb;
  c = mix(c, secondColor(), texel.g) * (texel.r / .784);
  c *= .95 + .1 * noise(floor(vBlock));
  c = illuminate(c, vNormal, vLight.x, vLight.y, vLight.z, sunlight(vShadow));
  c *= mix(1., vColor.a, .85);
  color = vec4(sqrt(fogged(c, length(vFromEye))), 1.);
}`;

const WATER_FRAGMENT = `${HEADER}
${BLOCK_INPUTS}
uniform float uTime;
uniform vec3 uEye;
${LIGHT}
void main() {
  vec3 m = vFromEye + uEye;
  float wave = sin(m.x * .9 + uTime * 1.1 + sin(m.z * .7)) * .5
    + sin(m.z * 1.3 - uTime * .9 + m.x * .35) * .5;
  vec3 n = normalize(vNormal + vec3(wave * .05, 0, wave * .04));
  vec3 toEye = normalize(-vFromEye);
  float edge = pow(1. - max(dot(n, toEye), 0.), 3.);
  vec3 c = mix(vec3(.05, .21, .33), vec3(.015, .06, .18), clamp(vLight.z * 1.4, 0., 1.));
  float sun = sunlight(vShadow);
  c = illuminate(c, n, vLight.x, vLight.y, 0., sun);
  c = mix(c, uFog * (.5 + .5 * vLight.x), edge * .65);
  float shine = pow(max(dot(n, normalize(uSun + toEye)), 0.), 120.) * sun * (1. - uNight);
  c += shine * vec3(1., .9, .7) * .7;
  float alpha = mix(.62, .93, clamp(vLight.z * 2. + edge, 0., 1.)) * uFade;
  color = vec4(sqrt(fogged(c, length(vFromEye))), alpha);
}`;

// The terrain of the tiles without blocks yet: a grid that takes its height from a texture. It has
// a skirt around it that covers the gap with its neighbors.
const TERRAIN_VERTEX = `${HEADER}
precision highp isampler2D;
uniform mat4 uView, uShadowView;
uniform vec3 uOrigin;
uniform float uRelief;
uniform int uCells;
uniform ivec2 uCorner;
uniform isampler2D uHeights;
out vec2 vColumn;
out vec3 vFromEye;
out vec3 vShadow;
void main() {
  int side = uCells + 2, cell = gl_VertexID / 6;
  ivec2 grid = ivec2(cell % side, cell / side) + ivec2[6](ivec2(0, 0), ivec2(0, 1), ivec2(1, 0),
    ivec2(1, 0), ivec2(0, 1), ivec2(1, 1))[gl_VertexID % 6];
  ivec2 at = clamp(grid - 1, ivec2(0), ivec2(uCells));
  bool skirt = any(notEqual(at, grid - 1));
  int step = ${TILE} / uCells;
  ivec2 column = clamp(uCorner + min(at * step, ivec2(${TILE - 1})), ivec2(0), ivec2(511));
  int height = texelFetch(uHeights, column, 0).r;
  float y = height < -900 ? ${SEA_LEVEL}. : float(height) + 1.;
  y = mix(${SEA_LEVEL}., y, uRelief) - (skirt ? 18. * uRelief : 0.);
  vColumn = vec2(uCorner) + vec2(at * step);
  vFromEye = vec3(float(at.x * step), y, float(at.y * step)) + uOrigin;
  vec4 s = uShadowView * vec4(vFromEye, 1.);
  vShadow = s.xyz * .5 + .5;
  vShadow.z -= .002;
  gl_Position = uView * vec4(vFromEye, 1.);
}`;

const TERRAIN_FRAGMENT = `${HEADER}
precision highp isampler2D;
in vec2 vColumn;
in vec3 vFromEye;
in vec3 vShadow;
uniform sampler2D uColors;
uniform isampler2D uHeights;
uniform float uRelief;
out vec4 color;
${LIGHT}
int heightAt(ivec2 column) {
  return texelFetch(uHeights, clamp(column, ivec2(0), ivec2(511)), 0).r;
}
void main() {
  vec4 texel = texture(uColors, vColumn / 512.);
  if (texel.a < .2) discard;
  ivec2 column = ivec2(vColumn);
  int here = heightAt(column);
  int west = heightAt(column + ivec2(-1, 0)), north = heightAt(column + ivec2(0, -1));
  float dx = west < -900 ? 0. : float(here - west);
  float dz = north < -900 ? 0. : float(here - north);
  bool water = texel.a < .75;
  if (water) { dx = 0.; dz = 0.; }
  float slope = clamp((dx + dz) * .5, -2., 2.);
  vec3 n = mix(vec3(0, 1, 0), normalize(vec3(-dx * .35, 1., -dz * .35)), uRelief);
  float sun = mix(1., sunlight(vShadow), uRelief);
  vec3 c = illuminate(texel.rgb * texel.rgb, n, 1., 0., 0., sun);
  c *= 1. + slope * mix(.2, .06, uRelief);
  color = vec4(sqrt(fogged(c, uRelief < .02 ? 0. : length(vFromEye))), 1.);
}`;

const SKY_VERTEX = `#version 300 es
out vec2 vPixel;
void main() {
  vPixel = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2) * 2. - 1.;
  gl_Position = vec4(vPixel, .99999, 1.);
}`;

// A square sun and stars, or the checkered table that the map lies on.
const SKY_FRAGMENT = `${HEADER}
in vec2 vPixel;
uniform mat4 uInverseView;
uniform vec3 uSun, uFog;
uniform float uNight, uRelief;
out vec4 color;
float noise(vec3 q) {
  q = fract(q * .3183 + .1) * 17.;
  return fract(q.x * q.y * q.z * (q.x + q.y + q.z));
}
void main() {
  vec4 far = uInverseView * vec4(vPixel, 1, 1), near = uInverseView * vec4(vPixel, -1, 1);
  vec3 d = normalize(far.xyz / far.w - near.xyz / near.w);
  vec3 zenith = mix(vec3(.12, .33, .72), vec3(.004, .008, .03), uNight);
  vec3 c = mix(uFog, zenith, smoothstep(-.02, .45, d.y));
  vec3 q = abs(d - uSun);
  float s = max(q.x, max(q.y, q.z));
  c += smoothstep(.05, .045, s) * mix(vec3(1., .9, .6), vec3(.5, .55, .65), uNight);
  c += exp(-s * 7.) * vec3(.25, .18, .08) * (1. - uNight);
  if (uNight > .4 && d.y > 0.) c += step(.9975, noise(floor(d * 170.))) * (uNight - .4) * d.y;
  vec2 g = gl_FragCoord.xy;
  float check = mod(floor(g.x / 12.) + floor(g.y / 12.), 2.);
  c = mix(mix(vec3(.006), vec3(.0085), check), c, smoothstep(.02, .35, uRelief));
  color = vec4(sqrt(c), 1.);
}`;

export const PROGRAMS = {
  blocks: [BLOCK_VERTEX, BLOCK_FRAGMENT],
  water: [BLOCK_VERTEX, WATER_FRAGMENT],
  terrain: [TERRAIN_VERTEX, TERRAIN_FRAGMENT],
  sky: [SKY_VERTEX, SKY_FRAGMENT],
};
