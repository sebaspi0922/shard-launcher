// Draws the world with WebGL 2: blocks where they are loaded, the terrain of the map elsewhere.

import { lerp, clamp, lookAlong, multiply, normalize, boxInView } from './matrices.mjs';
import { NO_HEIGHT, TILE } from './map.mjs';
import { CORNERS, VERTEX_BYTES, Vertices } from './mesh.mjs';
import { PROGRAMS, SHADOW_SIDE } from './shaders.mjs';
import { TEXTURE_SIDE, drawTextures } from './textures.mjs';

/** Side of a region in blocks: the map keeps one texture per region. */
const REGION = 512;
const VERTICES_PER_QUAD = 4;
const INDICES_PER_QUAD = 6;
/** Distance that the light of the sun covers, for the shadows. */
const SUN_DEPTH = 420;
/** ms that the blocks of a tile take to appear. */
const FADE = 450;
/** ms between two updates of the smaller versions of a map texture. */
const MIPMAP_EVERY = 400;
/** Texture units. */
const UNIT = { TEXTURES: 0, SHADOW: 1, COLORS: 2, HEIGHTS: 3 };

/** Cells per side of the terrain of a tile, by how far it is. */
function terrainCells(relief, distance) {
  if (relief < 0.03) return 1;
  if (distance < 420) return 64;
  return distance < 900 ? 32 : 8;
}

function fogColor(night) {
  return [lerp(0.5, 0.012, night), lerp(0.68, 0.02, night), lerp(0.9, 0.055, night)];
}

export class Renderer {
  /** `still` leaves out what moves by itself: the waves and the fade of the blocks. */
  constructor(canvas, gl, { coarse, still }) {
    this.canvas = canvas;
    this.gl = gl;
    this.still = still;
    this.scale = Math.min(devicePixelRatio || 1, coarse ? 1.5 : 2);
    this.withShadows = true;
    this.shadowsStale = true;
    /** Last shadow map: the view of the sun, where it was taken from and how far it reaches. */
    this.shadow = null;
    this.sun = [0, 1, 0];
    this.programs = {};
    for (const [name, sources] of Object.entries(PROGRAMS)) {
      this.programs[name] = this.compile(...sources);
    }
    this.textures = this.createTextureArray(!coarse);
    this.createShadowMap();
    this.indices = gl.createBuffer();
    this.quads = 0;
    this.noVertices = gl.createVertexArray();
    this.growIndices(1 << 16);
    this.player = this.uploadMesh(playerFigure());
  }

  // ---------- What stays in the graphics card ----------

  compile(vertex, fragment) {
    const { gl } = this;
    const program = gl.createProgram();
    for (const [type, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
      const shader = gl.createShader(type);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      gl.attachShader(program, shader);
      if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
        throw new Error(gl.getShaderInfoLog(shader));
      }
    }
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      throw new Error(gl.getProgramInfoLog(program));
    }
    const uniforms = {};
    for (let i = 0; i < gl.getProgramParameter(program, gl.ACTIVE_UNIFORMS); i++) {
      const { name } = gl.getActiveUniform(program, i);
      uniforms[name] = gl.getUniformLocation(program, name);
    }
    return { program, uniforms };
  }

  createTextureArray(sharpAtAnAngle) {
    const { gl } = this;
    const pixels = drawTextures();
    const layers = pixels.length / (TEXTURE_SIDE * TEXTURE_SIDE * 4);
    const target = gl.TEXTURE_2D_ARRAY;
    const texture = gl.createTexture();
    gl.bindTexture(target, texture);
    gl.texStorage3D(target, 5, gl.RGBA8, TEXTURE_SIDE, TEXTURE_SIDE, layers);
    gl.texSubImage3D(
      target, 0, 0, 0, 0, TEXTURE_SIDE, TEXTURE_SIDE, layers, gl.RGBA, gl.UNSIGNED_BYTE, pixels,
    );
    gl.generateMipmap(target);
    gl.texParameteri(target, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(target, gl.TEXTURE_MIN_FILTER, gl.NEAREST_MIPMAP_LINEAR);
    const anisotropy = sharpAtAnAngle && gl.getExtension('EXT_texture_filter_anisotropic');
    if (anisotropy) gl.texParameterf(target, anisotropy.TEXTURE_MAX_ANISOTROPY_EXT, 4);
    return texture;
  }

  createTexture(levels, format, side, parameters) {
    const { gl } = this;
    const texture = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texStorage2D(gl.TEXTURE_2D, levels, format, side, side);
    for (const [name, value] of Object.entries(parameters)) {
      gl.texParameteri(gl.TEXTURE_2D, gl[name], gl[value]);
    }
    return texture;
  }

  createShadowMap() {
    const { gl } = this;
    this.shadowMap = this.createTexture(1, gl.DEPTH_COMPONENT24, SHADOW_SIDE, {
      TEXTURE_COMPARE_MODE: 'COMPARE_REF_TO_TEXTURE',
      TEXTURE_COMPARE_FUNC: 'LEQUAL',
      TEXTURE_MIN_FILTER: 'LINEAR',
      TEXTURE_MAG_FILTER: 'LINEAR',
      TEXTURE_WRAP_S: 'CLAMP_TO_EDGE',
      TEXTURE_WRAP_T: 'CLAMP_TO_EDGE',
    });
    this.shadowFrame = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.shadowFrame);
    gl.framebufferTexture2D(
      gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, this.shadowMap, 0,
    );
    gl.drawBuffers([gl.NONE]);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  /** Every mesh shares the same indices: two triangles per quad. */
  growIndices(quads) {
    if (quads <= this.quads) return;
    this.quads = Math.ceil(quads * 1.3);
    const indices = new Uint32Array(this.quads * INDICES_PER_QUAD);
    for (let i = 0; i < this.quads; i++) {
      const first = i * VERTICES_PER_QUAD;
      indices.set(
        [first, first + 1, first + 2, first + 2, first + 1, first + 3], i * INDICES_PER_QUAD,
      );
    }
    const { gl } = this;
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, this.indices);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, indices, gl.STATIC_DRAW);
  }

  /** `bytes` are the vertices that `mesh.mjs` makes. */
  uploadMesh(bytes) {
    if (!bytes.length) return null;
    const { gl } = this;
    const quads = bytes.length / (VERTEX_BYTES * VERTICES_PER_QUAD);
    this.growIndices(quads);
    const array = gl.createVertexArray();
    const buffer = gl.createBuffer();
    gl.bindVertexArray(array);
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, bytes, gl.STATIC_DRAW);
    for (let i = 0; i < 4; i++) gl.enableVertexAttribArray(i);
    gl.vertexAttribPointer(0, 3, gl.SHORT, false, VERTEX_BYTES, 0);
    gl.vertexAttribIPointer(1, 2, gl.UNSIGNED_BYTE, VERTEX_BYTES, 6);
    gl.vertexAttribPointer(2, 4, gl.UNSIGNED_BYTE, true, VERTEX_BYTES, 8);
    gl.vertexAttribPointer(3, 4, gl.UNSIGNED_BYTE, true, VERTEX_BYTES, 12);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, this.indices);
    gl.bindVertexArray(null);
    return { array, buffer, quads };
  }

  deleteMesh(mesh) {
    if (!mesh) return;
    this.gl.deleteVertexArray(mesh.array);
    this.gl.deleteBuffer(mesh.buffer);
  }

  /** Textures for the map of a region, empty. */
  createRegionMap() {
    const { gl } = this;
    const edges = { TEXTURE_WRAP_S: 'CLAMP_TO_EDGE', TEXTURE_WRAP_T: 'CLAMP_TO_EDGE' };
    const colors = this.createTexture(10, gl.RGBA8, REGION, {
      TEXTURE_MAG_FILTER: 'NEAREST', TEXTURE_MIN_FILTER: 'LINEAR_MIPMAP_LINEAR', ...edges,
    });
    const heights = this.createTexture(1, gl.R16I, REGION, {
      TEXTURE_MAG_FILTER: 'NEAREST', TEXTURE_MIN_FILTER: 'NEAREST',
    });
    const none = new Int16Array(REGION * REGION).fill(NO_HEIGHT);
    gl.texSubImage2D(
      gl.TEXTURE_2D, 0, 0, 0, REGION, REGION, gl.RED_INTEGER, gl.SHORT, none,
    );
    return { colors, heights, stale: false, mipmapsAt: 0 };
  }

  deleteRegionMap(map) {
    this.gl.deleteTexture(map.colors);
    this.gl.deleteTexture(map.heights);
  }

  /** Puts the map of a tile in that of its region. */
  putTile(map, x, z, { colors, heights }) {
    const { gl } = this;
    gl.bindTexture(gl.TEXTURE_2D, map.colors);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, x, z, TILE, TILE, gl.RGBA, gl.UNSIGNED_BYTE, colors);
    gl.bindTexture(gl.TEXTURE_2D, map.heights);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, x, z, TILE, TILE, gl.RED_INTEGER, gl.SHORT, heights);
    map.stale = true;
  }

  // ---------- One frame ----------

  bind(unit, target, texture) {
    this.gl.activeTexture(this.gl.TEXTURE0 + unit);
    this.gl.bindTexture(target, texture);
  }

  /** Starts to use a program, with what all of them share. */
  use({ program, uniforms }, { camera, night }, shadowPass = false) {
    const { gl } = this;
    const hasShadow = !shadowPass && this.withShadows && this.shadow && camera.relief > 0.5;
    gl.useProgram(program);
    gl.uniformMatrix4fv(uniforms.uView, false, camera.view);
    gl.uniform1f(uniforms.uRelief, camera.relief);
    gl.uniform1f(uniforms.uNight, night);
    gl.uniform3fv(uniforms.uSun, this.sun);
    gl.uniform3fv(uniforms.uFog, fogColor(night));
    gl.uniform1f(uniforms.uFar, camera.fogDistance);
    gl.uniform1f(uniforms.uShadowPass, shadowPass ? 1 : 0);
    gl.uniform1f(uniforms.uHasShadow, hasShadow ? 1 : 0);
    if (this.shadow) {
      const view = shadowPass ? this.shadow.view : this.shadowViewFrom(camera.eye);
      gl.uniformMatrix4fv(uniforms.uShadowView, false, view);
    }
    gl.uniform1i(uniforms.uTextures, UNIT.TEXTURES);
    gl.uniform1i(uniforms.uShadow, UNIT.SHADOW);
    gl.uniform1i(uniforms.uColors, UNIT.COLORS);
    gl.uniform1i(uniforms.uHeights, UNIT.HEIGHTS);
    gl.uniform2f(uniforms.uTurn, 1, 0);
    gl.uniform1f(uniforms.uFade, 1);
    return uniforms;
  }

  /** The view of the sun, from where its map was taken, moved to the eye of now. */
  shadowViewFrom(eye) {
    const { view, center } = this.shadow;
    const [x, y, z] = eye.map((part, i) => part - center[i]);
    const out = new Float32Array(view);
    for (let i = 0; i < 4; i++) out[12 + i] += view[i] * x + view[4 + i] * y + view[8 + i] * z;
    return out;
  }

  drawMesh(mesh) {
    const { gl } = this;
    gl.bindVertexArray(mesh.array);
    gl.drawElements(gl.TRIANGLES, mesh.quads * INDICES_PER_QUAD, gl.UNSIGNED_INT, 0);
  }

  /** Whether the shadow map still covers what is in view. */
  shadowsCover(camera, reach) {
    if (this.shadowsStale || !this.shadow) return false;
    const moved = Math.hypot(camera.x - this.shadow.center[0], camera.z - this.shadow.center[2]);
    return moved < reach * 0.18 && Math.abs(reach / this.shadow.reach - 1) < 0.2;
  }

  drawShadows(scene) {
    const { gl } = this;
    const { camera, night, meshes } = scene;
    const reach = clamp(camera.distance * 1.15, 60, 260);
    this.sun = normalize([-0.52, lerp(0.62, 0.8, night) + 0.25, 0.38]);
    if (this.shadowsCover(camera, reach)) return;
    this.shadowsStale = false;
    const center = [camera.x, camera.y, camera.z];
    const flat = new Float32Array([
      1 / reach, 0, 0, 0, 0, 1 / reach, 0, 0, 0, 0, -1 / SUN_DEPTH, 0, 0, 0, 0, 1,
    ]);
    const view = multiply(flat, lookAlong(this.sun.map((part) => -part), [0, 1, 0]));
    this.shadow = { view, center, reach };
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.shadowFrame);
    gl.viewport(0, 0, SHADOW_SIDE, SHADOW_SIDE);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    gl.enable(gl.DEPTH_TEST);
    this.bind(UNIT.SHADOW, gl.TEXTURE_2D, null);
    this.bind(UNIT.TEXTURES, gl.TEXTURE_2D_ARRAY, this.textures);
    const uniforms = this.use(this.programs.blocks, scene, true);
    for (const { tx, tz, mesh } of meshes) {
      if (!mesh.solid) continue;
      const x = tx * TILE - center[0];
      const z = tz * TILE - center[2];
      const [low, high] = [mesh.minY - center[1], mesh.maxY - center[1]];
      if (!boxInView(view, [x, low, z], [x + TILE, high, z + TILE])) continue;
      gl.uniform3f(uniforms.uOrigin, x, -center[1], z);
      this.drawMesh(mesh.solid);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  fitCanvas() {
    const width = Math.round(this.canvas.clientWidth * this.scale);
    const height = Math.round(this.canvas.clientHeight * this.scale);
    if (this.canvas.width === width && this.canvas.height === height) return;
    this.canvas.width = width;
    this.canvas.height = height;
  }

  /**
   * Draws `scene`: the camera, the visible tiles from near to far, every mesh, the player and how
   * much of a night it is. Says whether something is still changing by itself, and whether there
   * is water in view.
   */
  draw(scene, time) {
    const { gl } = this;
    const { camera } = scene;
    this.fitCanvas();
    if (this.withShadows && camera.relief > 0.5) this.drawShadows(scene);
    else this.sun = normalize([-0.52, 1, 0.38]);
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
    this.bind(UNIT.SHADOW, gl.TEXTURE_2D, this.shadowMap);
    this.bind(UNIT.TEXTURES, gl.TEXTURE_2D_ARRAY, this.textures);
    const fading = this.drawBlocks(scene, time);
    this.drawPlayer(scene);
    const settling = this.drawTerrain(scene, time);
    this.drawSky(scene);
    const hasWater = this.drawWater(scene, time);
    gl.bindVertexArray(null);
    return { changing: fading || settling, hasWater };
  }

  placeTile(uniforms, camera, { tx, tz }) {
    const { eye } = camera;
    this.gl.uniform3f(uniforms.uOrigin, tx * TILE - eye[0], -eye[1], tz * TILE - eye[2]);
  }

  drawBlocks(scene, time) {
    const { gl } = this;
    const { camera, visible } = scene;
    const uniforms = this.use(this.programs.blocks, scene);
    let fading = false;
    for (const { tile } of visible) {
      tile.shown = 0;
      if (!tile.mesh || camera.relief <= 0.03) continue;
      tile.shown = this.still ? 1 : clamp((time - tile.mesh.since) / FADE, 0, 1);
      if (tile.shown < 1) fading = true;
      if (!tile.mesh.solid) continue;
      gl.uniform1f(uniforms.uFade, tile.shown);
      this.placeTile(uniforms, camera, tile);
      this.drawMesh(tile.mesh.solid);
    }
    return fading;
  }

  drawPlayer(scene) {
    const { gl } = this;
    const { camera, player } = scene;
    if (!player || camera.relief <= 0.3) return;
    const { uniforms } = this.programs.blocks;
    const turn = (-player.rotation * Math.PI) / 180;
    const [x, y, z] = [player.x, player.y, player.z].map((part, i) => part - camera.eye[i]);
    gl.uniform1f(uniforms.uFade, 1);
    gl.uniform2f(uniforms.uTurn, Math.cos(turn), Math.sin(turn));
    gl.uniform3f(uniforms.uOrigin, x, y, z);
    gl.uniform1f(uniforms.uRelief, 1);
    this.drawMesh(this.player);
  }

  /** The map, for the tiles whose blocks are not there yet. */
  drawTerrain(scene, time) {
    const { gl } = this;
    const { camera, visible } = scene;
    const uniforms = this.use(this.programs.terrain, scene);
    gl.bindVertexArray(this.noVertices);
    let bound = null;
    let settling = false;
    for (const { distance, tile } of visible) {
      const { map } = tile.region;
      if (!tile.heights || tile.shown >= 1) continue;
      if (map !== bound) {
        this.bind(UNIT.HEIGHTS, gl.TEXTURE_2D, map.heights);
        this.bind(UNIT.COLORS, gl.TEXTURE_2D, map.colors);
        if (map.stale && time - map.mipmapsAt > MIPMAP_EVERY) {
          gl.generateMipmap(gl.TEXTURE_2D);
          map.stale = false;
          map.mipmapsAt = time;
        }
        bound = map;
      }
      if (map.stale) settling = true;
      const cells = terrainCells(camera.relief, distance);
      gl.uniform1i(uniforms.uCells, cells);
      gl.uniform2i(uniforms.uCorner, (tile.tx & 7) * TILE, (tile.tz & 7) * TILE);
      this.placeTile(uniforms, camera, tile);
      gl.drawArrays(gl.TRIANGLES, 0, (cells + 2) * (cells + 2) * INDICES_PER_QUAD);
    }
    return settling;
  }

  drawSky(scene) {
    const { gl } = this;
    const uniforms = this.use(this.programs.sky, scene);
    gl.uniformMatrix4fv(uniforms.uInverseView, false, scene.camera.inverseView);
    gl.bindVertexArray(this.noVertices);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }

  /** The water, from far to near. */
  drawWater(scene, time) {
    const { gl } = this;
    const { camera, visible } = scene;
    if (camera.relief <= 0.03) return false;
    const withWater = visible.filter(({ tile }) => tile.shown && tile.mesh.water).reverse();
    if (!withWater.length) return false;
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.depthMask(false);
    const uniforms = this.use(this.programs.water, scene);
    gl.uniform1f(uniforms.uTime, this.still ? 0 : time / 1000);
    gl.uniform3f(uniforms.uEye, camera.eye[0] % 6283, 0, camera.eye[2] % 6283);
    for (const { tile } of withWater) {
      gl.uniform1f(uniforms.uFade, tile.shown);
      this.placeTile(uniforms, camera, tile);
      this.drawMesh(tile.mesh.water);
    }
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    return true;
  }
}

// ---------- The player ----------

const [PANTS, SHIRT, SKIN, HAIR, EYES] = [0x2b2f3a, 0xf9ae24, 0xc68e6a, 0x3a2416, 0x1a1a1a];
/** Boxes of a figure of its own, in 1/16 of a block: from, to and color. */
const FIGURE = [
  [[-4, 0, -2], [0, 12, 2], PANTS],
  [[0, 0, -2], [4, 12, 2], PANTS],
  [[-4, 12, -2], [4, 24, 2], SHIRT],
  [[-8, 12, -2], [-4, 24, 2], SHIRT],
  [[4, 12, -2], [8, 24, 2], SHIRT],
  [[-4, 24, -4], [4, 30, 4], SKIN],
  [[-4, 29, -4], [4, 32, 4], HAIR],
  [[-3, 26, 4], [-1, 28, 4], EYES],
  [[1, 26, 4], [3, 28, 4], EYES],
];

function playerFigure() {
  const vertices = new Vertices(FIGURE.length * 24 * VERTEX_BYTES);
  for (const [from, to, color] of FIGURE) {
    CORNERS.forEach((corners, face) => {
      for (const corner of corners) {
        const [x, y, z] = corner.map((end, axis) => (end ? to[axis] : from[axis]));
        vertices.push(x, y, z, face, 0, color, 255, 255, 60, 0);
      }
    });
  }
  return vertices.take();
}
