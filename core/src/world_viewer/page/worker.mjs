// A worker: reads regions of the world and turns tiles into maps and meshes. The page tells it
// which tile, and it asks Shard for the files it needs.

import { ChunkStore, DAMAGED } from './chunks.mjs';
import { TILE, buildMap } from './map.mjs';
import { CHUNKS_PER_SIDE, buildMesh, releaseMesher } from './mesh.mjs';

const CHUNKS_PER_TILE = TILE / 16;
/** Without work for this long, it gives back its memory. */
const REST_AFTER = 8000;

const store = new ChunkStore(fetchRegion, 260);
let working = 0;
let resting;

/** Bytes of a region file. Null if it is not there: the world may be gone, or trimmed. */
async function fetchRegion(rx, rz) {
  const response = await fetch(`region/${rx}/${rz}`);
  return response.ok ? new Uint8Array(await response.arrayBuffer()) : null;
}

/** `side` x `side` chunks, by rows, from `first` chunks before the tile. */
function chunksAround(tx, tz, first, side) {
  const loading = [];
  for (let j = 0; j < side; j++) {
    for (let i = 0; i < side; i++) {
      loading.push(store.chunk(CHUNKS_PER_TILE * tx + i - first, CHUNKS_PER_TILE * tz + j - first));
    }
  }
  return Promise.all(loading);
}

async function run({ task, tx, tz, fresh }) {
  if (fresh) store.forget(tx, tz);
  const chunks = task === 'map'
    ? await chunksAround(tx, tz, 0, CHUNKS_PER_TILE)
    : await chunksAround(tx, tz, 1, CHUNKS_PER_SIDE);
  const damaged = chunks.includes(DAMAGED);
  const readable = chunks.map((chunk) => (chunk === DAMAGED ? null : chunk));
  return { damaged, result: task === 'map' ? buildMap(readable) : buildMesh(readable) };
}

function buffersOf(result) {
  if (!result) return [];
  const arrays = result.colors ? [result.colors, result.heights] : [result.solid, result.water];
  return arrays.map((array) => array.buffer);
}

function rest() {
  store.clear();
  releaseMesher();
}

self.onmessage = async ({ data }) => {
  clearTimeout(resting);
  working++;
  let answer;
  try {
    answer = await run(data);
  } catch (error) {
    // Shard did not answer, or this tile is too much for the browser.
    answer = { result: null, damaged: true, error: String(error) };
  }
  const { task, tx, tz } = data;
  self.postMessage({ task, tx, tz, ...answer }, buffersOf(answer.result));
  working--;
  if (!working) resting = setTimeout(rest, REST_AFTER);
};
