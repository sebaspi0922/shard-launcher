// The page: what Shard says of the world, the buttons and the messages.

import { Viewer } from './viewer.mjs';

/** ms between two "still here" to Shard, that stops serving the world without them. */
const STILL_HERE_EVERY = 45_000;

const find = (id) => document.getElementById(id);
const canvas = find('world');
let texts = {};
let stopped = false;

async function load(name) {
  const response = await fetch(name);
  if (!response.ok) throw new Error(`${name}: ${response.status}`);
  return response.json();
}

function translate() {
  for (const element of document.querySelectorAll('[data-text]')) {
    element.textContent = texts[element.dataset.text];
  }
  for (const element of document.querySelectorAll('[data-label]')) {
    element.setAttribute('aria-label', texts[element.dataset.label]);
  }
}

/** A message that stays: nothing else can be done on this page. */
function stopWith(key) {
  if (stopped) return;
  stopped = true;
  find('loading').hidden = true;
  find('message').textContent = texts[key];
  find('message').hidden = false;
}

/** Tells Shard that the page is still open, and the person if Shard is gone. */
async function stayInTouch() {
  try {
    if ((await fetch('alive')).ok) return;
  } catch {
    // Nobody answers: the same as a world that is not served anymore.
  }
  stopWith('worldViewerLost');
}

const ELSEWHERE = {
  nether: 'worldViewerInNether', end: 'worldViewerInEnd', other: 'worldViewerInOther',
};

/** The name of the world comes from its files: it only ever goes in as text. */
function describe({ name, version, player, elsewhere }) {
  document.title = name;
  find('name').textContent = name;
  find('version').textContent = `Java ${version}`;
  find('elsewhere').hidden = !elsewhere;
  if (elsewhere) find('elsewhere').textContent = texts[ELSEWHERE[elsewhere]];
  find('home').textContent = texts[player ? 'worldViewerPlayer' : 'worldViewerSpawn'];
}

function showSign(sign) {
  find('sign').hidden = !sign;
  if (!sign) return;
  const { place: [x, y], below } = sign;
  find('sign').style.transform = `translate(${x.toFixed(1)}px,${y.toFixed(1)}px)`;
  find('sign-text').textContent = below
    ? texts.worldViewerHereBelow.replace('{blocks}', below)
    : texts.worldViewerHere;
}

function showLoading({ progress, tiles }) {
  if (find('loading').hidden) return;
  find('progress').style.width = `${100 * progress}%`;
  if (progress < 1) return;
  find('loading').hidden = true;
  if (!tiles.foundSomething) stopWith('worldViewerNothing');
}

function showState(viewer) {
  const isMap = viewer.camera.relief < 0.5;
  find('map').setAttribute('aria-pressed', isMap);
  find('relief').setAttribute('aria-pressed', !isMap);
  find('spin').setAttribute('aria-pressed', viewer.spinning);
  find('needle').style.transform = `rotate(${-viewer.camera.heading}rad)`;
  showSign(viewer.sign());
  showLoading(viewer);
}

function connect(viewer) {
  find('map').onclick = () => viewer.goToMap();
  find('relief').onclick = () => viewer.goTo3d();
  find('home').onclick = () => viewer.goHome();
  find('spin').onclick = () => viewer.toggleSpin();
  find('north').onclick = () => viewer.faceNorth();
  find('night').oninput = ({ target }) => viewer.setNight(target.value / 100);
  canvas.addEventListener('webglcontextlost', () => stopWith('worldViewerContextLost'));
  setInterval(stayInTouch, STILL_HERE_EVERY);
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) stayInTouch();
  });
  addEventListener('pageshow', stayInTouch);
}

async function start() {
  const { language, texts: translated } = await load('texts.json');
  document.documentElement.lang = language;
  texts = translated;
  translate();
  const world = await load('world.json');
  describe(world);
  const gl = canvas.getContext('webgl2', {
    antialias: true, alpha: false, powerPreference: 'high-performance',
  });
  if (!gl) {
    stopWith('worldViewerNoWebgl');
    return;
  }
  const viewer = new Viewer(canvas, gl, world, {
    frame: showState,
    trouble: stayInTouch,
    // A worker that does not open may only mean that Shard was closed.
    failure: () => stayInTouch().then(() => stopWith('worldViewerFailed')),
  });
  connect(viewer);
  viewer.arrive();
  // For the tests of the drawing: nothing on the page uses it.
  globalThis.worldViewer = viewer;
}

start().catch((error) => {
  console.error(error);
  stopWith(texts.worldViewerFailed ? 'worldViewerFailed' : 'worldViewerLost');
});
