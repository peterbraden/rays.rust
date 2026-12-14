// The scene builder: an outline and property editor over a scene file, with a live preview.
//
// The scene file (the same JSON the command line renders) is the document being edited; `doc`
// holds it parsed. Every edit, from the property fields, the camera controls or the JSON text,
// changes `doc` and restarts the preview. The preview is the real path tracer, compiled to
// WebAssembly and run in web workers (see worker.js): each holds its own copy of the scene and
// renders different layers, which are added up here and drawn as they arrive.
import { instantiate } from './rays.js';
import { Raycaster } from './raycaster.js';

const $ = id => document.getElementById(id);
const canvas = $('canvas');
const ctx = canvas.getContext('2d');

// ---------------------------------------------------------------------------------------
// The document

const STARTER = {
    width: 640, height: 400,
    supersamples: 64, samples_per_chunk: 1, max_depth: 6,
    shadow_bias: 0.0001,
    background: [0, 0, 0],
    // Sunlight from the sky's sun: what lights clouds, and casts the shadows.
    sun: { intensity: 3 },
    output: { tonemap: 'reinhard' },
    camera: { location: [0, 3, 11], lookat: [0, 1, 0], up: [0, 1, 0], angle: 0.5, aperture: 0 },
    materials: {
        WHITE: { type: 'lambertian', albedo: [0.85, 0.85, 0.85] },
        DARK: { type: 'lambertian', albedo: [0.15, 0.15, 0.17] },
        RED: { type: 'lambertian', albedo: [0.8, 0.15, 0.1] },
        GOLD: { type: 'metal', reflective: [1, 0.85, 0.57], roughness: 0.1 },
        GLASS: { type: 'dielectric', refractive_index: 1.5, attenuate: [1, 1, 1] },
    },
    media: {
        TILES: { type: 'checkered-y-plane', m1: 'WHITE', m2: 'DARK', xsize: 2, zsize: 2 },
    },
    lights: [],
    objects: [
        { type: 'skysphere', sun_direction: [1, 2, 1] },
        { type: 'checkeredplane', y: 0, medium: 'TILES' },
        { type: 'sphere', location: [-2.2, 1, 0], radius: 1, material: 'RED' },
        { type: 'sphere', location: [0, 1, 0], radius: 1, material: 'GLASS' },
        { type: 'sphere', location: [2.2, 1, 0], radius: 1, material: 'GOLD' },
    ],
};

// Scene files in the repository, by path from its root (which is where their own asset paths
// start from too).
const SCENES = [
    'demo/benchmarks/spheres.json', 'demo/demo.json', 'demo/benchmarks/glossy-sun.json',
    'demo/benchmarks/lamps.json', 'demo/scenes/block-terrain.json', 'demo/scenes/fireworks.json',
    'demo/scenes/ocean-1.json', 'demo/scenes/ocean-boat.json', 'demo/scenes/grass-meadow.json',
];

// What scene files may contain, from the renderer (src/schema.json): filled in at start.
let schema = { sections: {}, objects: {}, materials: {}, media: {} };

// Things to add that are arrangements rather than types.
const EXTRAS = {
    // The file's teapot is 32 units long and centred on the origin: scaled to 3.2, and lifted to sit on y = 0.
    'Teapot (mesh)': () => ({
        type: 'transform', translate: [0, 0.79, 3], rotate: { yaw: 0 }, material: 'M',
        item: { type: 'smoothmesh', src: 'demo/teapot-normals.obj', scale: [0.1, 0.1, 0.1] },
    }),
};

// Parts of the scene file with their own place in the outline; the rest are "settings".
const SECTIONS = ['camera', 'sun', 'output', 'materials', 'media', 'geometries', 'lights', 'objects', 'variables'];
const LIST_SECTIONS = { materials: 'Materials', media: 'Media', geometries: 'Geometries', lights: 'Lights', objects: 'Objects' };

let doc = structuredClone(STARTER);
let selection = ['objects', 4];   // a path into doc, or ['settings']

function nodeAt(path) {
    if (path[0] === 'settings') { return doc; }
    return path.reduce((o, k) => (o == null ? undefined : o[k]), doc);
}

// ---------------------------------------------------------------------------------------
// The preview

const workerCount = Math.max(1, Math.min(
    Number(new URLSearchParams(location.search).get('workers')) || (navigator.hardwareConcurrency || 4) - 1, 16));
const workers = [];
let encoder = null;          // a renderer instance on this thread, for encoding only
let gen = 0;                 // generation of the scene/camera being shown
let pw = 0, ph = 0;          // preview size in pixels
let sums = null;             // Float32Array, linear sums, 3 per pixel
let rowSamples = null;       // Uint32Array, samples added to each row so far
let image = null;            // ImageData on the canvas
let dirty = false;
let stats = { rays: 0, since: 0, buildMs: 0, built: 0, rendering: false };
const assetCache = new Map();   // path -> Promise<Uint8Array | null>
// Render servers (`rays serve`) share the work when there are any: see "Render servers" below.
// Of every STRIDE layer numbers, the first workerCount belong to the workers, one each, and
// the rest to servers, one each: nobody renders a layer twice, and none need be told what the
// others are doing.
const STALE_BUILD_MS = 1500;    // a superseded build older than this is abandoned (see restartScene)
const MAX_SERVERS = 8;
const STRIDE = workerCount + MAX_SERVERS;
const CLIENT = Math.random().toString(36).slice(2);   // tells this page's requests from another's
let servers = [];               // { url, threads, slot, sceneJson, sceneId, abort }

// While the camera is being moved, the GPU's own frames (moveCamera) or else the realtime raycaster's stand in for the
// path-traced image (raycaster.js; `?shading=` chooses how the raycaster shades).
const raycaster = new Raycaster({ scale: 0.5, shading: new URLSearchParams(location.search).get('shading') ?? '' });
let interacting = false;        // the camera is being moved
let idleTimer = 0;
let pickId = 0;
const picks = new Map();

function previewSize() {
    const long = Number($('preview-size').value);
    const w = typeof doc.width === 'number' ? doc.width : 640;
    const h = typeof doc.height === 'number' ? doc.height : 480;
    const s = long / Math.max(w, h);
    return [Math.max(8, Math.round(w * s)), Math.max(8, Math.round(h * s))];
}

// The scene as the workers render it: at preview size, one sample per pixel per layer.
function previewDoc() {
    const [w, h] = previewSize();
    const objects = Array.isArray(doc.objects) ? doc.objects.map(o => previewSky(previewLandscape(o))) : doc.objects;
    return { ...doc, width: w, height: h, samples_per_chunk: 1, objects };
}

// The preview needs less precision than the full render, and is built at every page load.
//
// A full-scale landscape is meshed for it no finer than this many vertices along each ring of
// its clipmap (its `resolution`, 384 unless the scene says), and its globe half as finely: at
// 64, a twentieth of the triangles, built in a quarter of the time of 128, with the same
// shapes and the ridgelines a little softer. The world (its cache, src/world.rs) doesn't
// depend on the mesh, so it is shared with the full render. `?landscape_resolution=` changes
// it.
const PREVIEW_LANDSCAPE_RESOLUTION = Number(new URLSearchParams(location.search).get('landscape_resolution')) || 64;
// Nor is its ground displaced, or strewn with its own boulders, about the camera (a landscape
// near the ground does both unless the scene says not to): nested grids of up to 512 by 512
// to displace (40 to 80 s to build in the browser), finer than the raycaster sees anyway (it
// takes displaced ground at its heightmap's cells). `?landscape_detail=1` keeps them.
const PREVIEW_LANDSCAPE_DETAIL = new URLSearchParams(location.search).get('landscape_detail') === '1';
function previewLandscape(o) {
    if (o?.type !== 'landscape' || o.scale !== undefined) { return o; }
    if (o.resolution !== undefined && typeof o.resolution !== 'number') { return o; }   // a variable
    const resolution = Math.min(o.resolution ?? 384, PREVIEW_LANDSCAPE_RESOLUTION);
    const globe = typeof o.globe === 'number' ? Math.min(o.globe, Math.max(16, Math.round(resolution / 2))) : Math.max(16, Math.round(resolution / 2));
    const detail = PREVIEW_LANDSCAPE_DETAIL ? {} : { displacement: false, boulders: false };
    return { ...o, resolution, globe, ...detail };
}

// A sky's view table is built for the preview a quarter of the size each way (`lut_size`, 256
// by 128 unless the scene says): a sixteenth of the work (0.34 s rather than 4.6 s on one
// thread natively), and within 0.4% of the full table's sky everywhere (0.12% on average; the
// table is smooth, the sun's glow being added after it). The full-size table kept in a cache
// (19 MB) is then not fetched either: the preview's is a table of its own, built here.
function previewSky(o) {
    if (o?.type !== 'skysphere' || o.lut_size !== undefined || o.lut === false) { return o; }
    return { ...o, lut_size: [64, 32] };
}

// Paths of files the scene refers to, wherever they appear.
function assetPaths(value, found = new Set()) {
    if (typeof value === 'string') {
        if (/\.(obj|ply|wo3|png|jpe?g|exr|hdr|tga|bmp|tiff?|ttf|otf)$/i.test(value)) { found.add(value); }
    } else if (value && typeof value === 'object') {
        for (const v of Object.values(value)) { assetPaths(v, found); }
    }
    return found;
}

// The files the scene keeps in `cache` directories, as the command line keeps them: its
// landscapes' worlds (each world's manifest names a file for each of its stages,
// src/world.rs), given which the workers read a world rather than simulate it, which takes
// minutes; and its skies' tables (src/skysphere.rs), seconds to build. A world that hasn't
// been built (no manifest) is simulated in the browser, and `worldNote` says so; tables not
// yet made are built.
let worldNote = '';
async function worldFiles(json) {
    let tables = [];
    try {
        tables = encoder.cachedFiles(json);
    } catch (e) {
        return spent([]);
    }
    // Tables are fetched with the rest; one not there yet is left out.
    const files = (await Promise.all(tables.map(p => fetchAsset(p).then(() => p, () => null)))).filter(Boolean);
    // A world can be named only once another is read (a camera `above_ground`, put above the
    // ground of a first world: see `SceneFile::world_manifests`), so ask again with each
    // round's files given to the renderer here, until nothing new is named.
    const seen = new Set();
    const missing = [];
    for (let round = 0; round < 4; round++) {
        let manifests;
        try {
            manifests = encoder.worldManifests(json).filter(m => !seen.has(m));
        } catch (e) {
            return spent(files);
        }
        if (!manifests.length) { break; }
        for (const path of manifests) {
            seen.add(path);
            let bytes, manifest;
            try {
                bytes = await fetchAsset(path);
                manifest = JSON.parse(new TextDecoder().decode(bytes));
            } catch (e) {
                missing.push(path);
                continue;
            }
            encoder.addAsset(path, bytes);
            const dir = path.slice(0, path.lastIndexOf('/') + 1);
            for (const stage of manifest.stages ?? []) {
                if (!stage.file) { continue; }
                const file = dir + stage.file;
                files.push(file);
                try { encoder.addAsset(file, await fetchAsset(file)); } catch (e) { /* the build says what is missing */ }
            }
        }
    }
    worldNote = missing.length
        ? `simulating the landscape's world here (slow): render the scene once with the command line to keep it in ${missing.map(p => p.slice(0, p.lastIndexOf('/'))).join(', ')}`
        : '';
    return files;
}

// The renderer on this thread panicked (on a scene the workers' build will say what is wrong
// with): start another, and carry on with what was found.
function spent(files) {
    encoder = null;
    instantiate().then(r => { encoder = r; });
    return files;
}

function fetchAsset(path) {
    if (!assetCache.has(path)) {
        assetCache.set(path, (async () => {
            const response = await fetch(new URL('../' + path, location.href));
            if (!response.ok) { throw new Error(`Can't load ${path} (${response.status})`); }
            return new Uint8Array(await response.arrayBuffer());
        })().catch(e => { assetCache.delete(path); throw e; }));
    }
    return assetCache.get(path);
}

function resetAccumulation() {
    [pw, ph] = previewSize();
    sums = new Float32Array(pw * ph * 3);
    rowSamples = new Uint32Array(ph);
    if (canvas.width !== pw || canvas.height !== ph || !image) {
        canvas.width = pw; canvas.height = ph;
        image = ctx.createImageData(pw, ph);
        // Opaque black until the first rows arrive.
        for (let i = 3; i < image.data.length; i += 4) { image.data[i] = 255; }
        ctx.putImageData(image, 0, 0);
    }
    stats.rays = 0; stats.since = performance.now(); stats.serverLayers = 0;
}

// Rebuild the scene in every worker and start rendering again.
async function restartScene() {
    const mine = ++gen;
    gpu = null;
    showError(null);
    interacting = false; raycaster.cancel();
    stats.built = 0; stats.buildMs = 0; stats.rendering = false;
    // A worker still building the scene this one replaces can't hear about it until it has
    // finished: a build is one long call. A worker that has been at it for a while is
    // replaced, rather than waited on for a scene nobody wants. Replacing costs what the
    // worker had kept from earlier builds (the sky's tables, unchanged objects), so it is not
    // done to a worker on its first build, which is mostly spent making exactly those and
    // would only be spent again; nor to one that is about to finish anyway.
    const now = performance.now();
    workers.forEach((w, index) => {
        if (w.building && w.warm && now - w.buildStart > STALE_BUILD_MS) {
            w.terminate();
            workers[index] = spawnWorker(index);
        } else {
            w.postMessage({ type: 'stop' });
        }
    });
    const json = JSON.stringify(previewDoc());
    try {
        const paths = [...assetPaths(doc), ...(encoder ? await worldFiles(json) : [])];
        if (mine !== gen) { return; }
        // A file that can't be fetched is left out: the scan above also finds paths in parts
        // of the file the renderer ignores, and if the file is needed the renderer says so.
        const files = await Promise.all(paths.map(p => fetchAsset(p).catch(() => null)));
        if (mine !== gen) { return; }
        sceneFiles = paths.map((path, i) => [path, files[i]]).filter(([, bytes]) => bytes);
        paths.forEach((path, i) => {
            if (!files[i]) { return; }
            for (const w of workers) {
                if (!w.assets.has(path)) { w.assets.add(path); w.postMessage({ type: 'asset', path, bytes: files[i] }); }
            }
        });
    } catch (e) {
        if (mine === gen) { showError(e.message); }
        return;
    }
    resetAccumulation();
    // The workers build the scene whoever renders it (they answer clicks and raycast while the camera moves),
    // and start rendering it at once; the GPU takes over if and when it is ready.
    for (const w of workers) {
        if (!w.building) { w.buildStart = performance.now(); }
        w.building = true;
        w.postMessage({ type: 'scene', gen: mine, json });
    }
    for (const s of servers) { serverLoop(s, mine, json); }
    if (wantGpu()) { renderOnGpu(mine, json, sceneFiles); } else { gpuWorker?.postMessage({ type: 'stop' }); }
    updateStatus();
}

// Keep the built scene and render it from a new camera.
function restartCamera() {
    const c = doc.camera;
    const plain = c && typeof c === 'object' && !JSON.stringify(c).includes('"$');
    if (!plain || stats.built < workers.length) {
        // Variables are substituted when the scene is built, and a scene still building would
        // start from its old camera: build again in both cases.
        scheduleScene();
        return;
    }
    const mine = ++gen;
    gpu = null;
    resetAccumulation();
    const json = JSON.stringify(c);
    for (const w of workers) { w.postMessage({ type: 'camera', gen: mine, json }); }
    for (const s of servers) { if (s.sceneJson) { serverLoop(s, mine, s.sceneJson); } }
    // The GPU keeps its scene too, and starts the picture again from the new camera.
    if (wantGpu()) {
        gpuWorker ??= spawnGpuWorker();
        gpuWorker.postMessage({ type: 'camera', gen: mine, camera: json, scene: JSON.stringify(previewDoc()) });
    }
}

let sceneFiles = [];     // the current scene's assets, by path, as fetched

// ---------------------------------------------------------------------------------------
// The GPU
//
// Where the browser has WebGPU and the scene can be flattened for it (triangles, spheres and
// the simpler materials: `rays::wavefront::flat`), the GPU path tracer renders the picture,
// in a worker of its own (gpu-worker.js). The render workers and servers always start on a
// scene, so there is a picture while the GPU's copy is made; when the GPU worker says it is
// ready they stop (the workers keep the scene, for picking and raycasting) and its pictures
// replace theirs. If the GPU can't take the scene, or "CPU" is chosen, they simply carry on,
// and the status line says why the GPU didn't.

let gpuWorker = null;
let gpu = null;          // { gen, adapter, passes }: the GPU is rendering the picture shown
let gpuWhyNot = '';      // why the last scene wasn't rendered on the GPU
let gpuAdapter = false;  // the browser has WebGPU and offered an adapter (asked once, at start)

function rendererChoice() {
    return $('renderer').value;
}

function wantGpu() {
    return rendererChoice() !== 'cpu' && gpuAdapter;
}

function spawnGpuWorker() {
    const w = new Worker(new URL('gpu-worker.js', import.meta.url), { type: 'module' });
    w.assets = new Set();
    w.onmessage = onGpuMessage;
    w.onerror = e => { gpuWhyNot = `its worker failed: ${e.message}`; gpu = null; };
    return w;
}

// Have the GPU render generation `mine`; `files` are the scene's assets, by path.
function renderOnGpu(mine, json, files = []) {
    gpuWorker ??= spawnGpuWorker();
    for (const [path, bytes] of files) {
        if (!gpuWorker.assets.has(path)) { gpuWorker.assets.add(path); gpuWorker.postMessage({ type: 'asset', path, bytes }); }
    }
    gpuWorker.postMessage({ type: 'scene', gen: mine, json });
}

function onGpuMessage({ data: m }) {
    if (m.gen !== gen) { return; }
    if (m.type === 'ready') {
        // From here the picture is the GPU's.
        gpu = { gen: m.gen, adapter: m.adapter, passes: 0 };
        gpuWhyNot = '';
        for (const w of workers) { w.postMessage({ type: 'render', on: false }); }
        for (const s of servers) { s.abort?.abort(); }
    } else if (m.type === 'frame') {
        if (!gpu || m.width !== pw || m.height !== ph) { return; }
        image.data.set(m.pixels);
        ctx.putImageData(image, 0, 0);
        gpu.passes = m.passes;
        rowSamples.fill(m.passes);
        stats.rendering = true;
        $('status').textContent = `${pw}×${ph} · ${interacting ? 'moving · ' : ''}${m.passes} samples/pixel · GPU: ${gpu.adapter}`;
    } else if (m.type === 'refused') {
        // The CPU carries on with it.
        gpuWhyNot = m.message.startsWith('no GPU adapter') ? 'the browser offered no GPU adapter' : m.message;
        updateStatus();
    } else if (m.type === 'error') {
        gpu = null;
        gpuWhyNot = m.message;
        // The workers stopped when the GPU took over: have them carry on.
        for (const w of workers) { w.postMessage({ type: 'render', on: true }); }
        updateStatus();
    }
}

const cameraIsPlain = () => doc.camera && typeof doc.camera === 'object' && !JSON.stringify(doc.camera).includes('"$');

// The camera is being moved by hand: follow it until the move ends. With the scene on the
// GPU, by the GPU's own frames: its first picture from a camera is a sample a pixel, path
// traced, as quick as the raycaster's and the picture itself (gpu-worker.js keeps to the
// newest camera, so it follows as fast as it can read pictures back). Otherwise with the
// raycaster.
function moveCamera() {
    if (!cameraIsPlain() || stats.built < workers.length) { restartCamera(); return; }
    interacting = true;
    dirty = false;
    if (gpu && gpuWorker) { followOnGpu(); } else { requestRaycast(); }
    // A drag ends when the pointer is released; the wheel and the keys, when they go quiet.
    clearTimeout(idleTimer);
    if (!drag) { idleTimer = setTimeout(endInteraction, 300); }
}

// The GPU's picture from the current camera. `gpu` stays set: the GPU is still what shows the
// picture, and its frames from earlier cameras are passed over by their generation.
function followOnGpu() {
    const mine = ++gen;
    gpuWorker.postMessage({ type: 'camera', gen: mine, camera: JSON.stringify(doc.camera), scene: JSON.stringify(previewDoc()) });
}

// A raycast frame from the current camera. While one is being made, this only asks for
// another once it is done (see raycaster.js).
function requestRaycast() {
    if (raycaster.busy) { raycaster.queue(); return; }
    const mine = ++gen;
    gpu = null;
    gpuWorker?.postMessage({ type: 'stop' });
    raycaster.request(mine, workers, doc.camera, pw, ph);
}

function onRaycast(m) {
    const frame = raycaster.receive(m);
    if (!frame) { return; }
    drawRaycast(frame);
    if (raycaster.takeQueued()) { requestRaycast(); } else if (!interacting) { restartCamera(); }
}

// Show a raycast frame, scaled up to the preview. It also becomes the picture the
// path-traced rows replace as they arrive.
function drawRaycast(frame) {
    if (!encoder) { return; }
    let rgba;
    try {
        rgba = encoder.encode(frame.values, 1, doc.output && typeof doc.output === 'object' ? doc.output : null);
    } catch (e) {
        encoder = null;
        instantiate().then(r => { encoder = r; });
        return;
    }
    raycaster.draw(ctx, rgba, frame, pw, ph);
    image = ctx.getImageData(0, 0, pw, ph);
    $('status').textContent = `${pw}×${ph} · moving (raycast)`;
}

// The move is over: path trace from where the camera now is.
function endInteraction() {
    clearTimeout(idleTimer);
    if (!interacting) { return; }
    interacting = false;
    if (!raycaster.busy) { restartCamera(); }
}

let sceneTimer = 0;
function scheduleScene(delay = 120) {
    clearTimeout(sceneTimer);
    sceneTimer = setTimeout(restartScene, delay);
}

// ---------------------------------------------------------------------------------------
// Render servers
//
// A server (`rays serve`, src/server.rs) builds the same scene and renders whole layers on
// all its cores; what it sends back is added to the picture exactly as a worker's bands are.
// The page looks for servers when it starts: the one it was served from, if that is one, and
// any named in the address (?servers=http://host:8787,...) or kept from last time. With none,
// the workers do everything, as before.

function serverCandidates() {
    const named = new URLSearchParams(location.search).get('servers');
    let kept = [];
    try { kept = JSON.parse(localStorage.getItem('rays-servers') ?? '[]'); } catch (e) { /* no storage: nothing kept */ }
    const list = [location.origin, ...(named ? named.split(',') : kept)];
    return [...new Set(list.map(u => u.trim().replace(/\/+$/, '')).filter(u => /^https?:/.test(u)))];
}

async function findServers() {
    const found = await Promise.all(serverCandidates().map(async url => {
        try {
            const r = await fetch(url + '/api/health', { signal: AbortSignal.timeout(2500) });
            const h = r.ok ? await r.json() : null;
            return h?.name === 'rays' ? { url, threads: h.threads } : null;
        } catch (e) {
            return null;
        }
    }));
    servers = found.filter(Boolean).slice(0, MAX_SERVERS).map((s, slot) => ({ ...s, slot, sceneJson: null, sceneId: null, abort: null }));
}

// Change which servers are used, and start again with them.
async function setServers(urls) {
    try { localStorage.setItem('rays-servers', JSON.stringify(urls)); } catch (e) { /* not kept, then */ }
    for (const s of servers) { s.abort?.abort(); }
    const u = new URL(location.href);
    u.searchParams.delete('servers');
    history.replaceState(null, '', u);
    await findServers();
    restartScene();
}

// Have a server render its layers of generation `mine` for as long as that is what is shown.
async function serverLoop(server, mine, json) {
    server.abort?.abort();
    const abort = server.abort = new AbortController();
    const post = (path, body) => fetch(server.url + path, { method: 'POST', body, signal: abort.signal });
    try {
        for (let k = 0; gen === mine && k < 4096; k++) {
            if (server.sceneJson !== json) {
                const r = await post('/api/scene', json);
                if (!r.ok) { return; }   // an invalid scene: the workers report the same error
                server.sceneId = (await r.json()).id;
                server.sceneJson = json;
            }
            const layer = workerCount + server.slot + k * STRIDE;
            const r = await post('/api/render', JSON.stringify({
                scene: server.sceneId, layer, client: CLIENT, gen: mine,
                // The view may have moved since the scene was built.
                camera: cameraIsPlain() ? doc.camera : null,
            }));
            if (r.status === 404) { server.sceneJson = null; k--; continue; }   // it has forgotten the scene
            if (!r.ok) { return; }
            const layerSums = new Float32Array(await r.arrayBuffer());
            if (gen !== mine || layerSums.length !== sums.length) { return; }
            for (let i = 0; i < layerSums.length; i++) { sums[i] += layerSums[i]; }
            for (let y = 0; y < ph; y++) { rowSamples[y] += 1; }
            stats.serverLayers += 1;
            stats.rendering = true;
            dirty = true;
        }
    } catch (e) {
        // Superseded (aborted), or the server has gone: either way the workers carry on.
        if (e.name !== 'AbortError') { server.sceneJson = null; }
    }
}

function spawnWorker(index) {
    const w = new Worker(new URL('worker.js', import.meta.url), { type: 'module' });
    w.onmessage = onWorkerMessage;
    w.onerror = e => showError(`Render worker failed: ${e.message}`);
    w.building = false;      // it has been sent a scene and hasn't answered yet
    w.buildStart = 0;        // when the build it is busy with was asked for
    w.warm = false;          // it has built a scene before, so has things kept from it
    w.assets = new Set();    // paths of the files it has been given
    w.postMessage({ type: 'init', index, count: workerCount, stride: STRIDE });
    return w;
}

function onWorkerMessage({ data: m, target }) {
    // A worker answers every scene it is sent, in turn; it is free once it answers the latest.
    if ((m.type === 'built' || m.type === 'error') && m.gen === gen) { target.building = false; }
    if (m.type === 'built') { target.warm = true; }
    if (m.type === 'picked') {
        picks.get(m.id)?.(m.index);
        picks.delete(m.id);
        return;
    }
    if (m.gen !== gen) { return; }
    if (m.type === 'raycast') {
        onRaycast(m);
    } else if (m.type === 'built') {
        stats.built += 1;
        stats.buildMs = Math.max(stats.buildMs, m.ms);
        if (stats.built === 1) { stats.since = performance.now(); }
    } else if (m.type === 'band') {
        if (m.sums.length !== (m.y1 - m.y0) * pw * 3) { return; }
        const at = m.y0 * pw * 3;
        for (let i = 0; i < m.sums.length; i++) { sums[at + i] += m.sums[i]; }
        for (let y = m.y0; y < m.y1; y++) { rowSamples[y] += 1; }
        stats.rays += m.rays;
        stats.rendering = true;
        dirty = true;
    } else if (m.type === 'error') {
        showError(m.message);
        // A frame a worker couldn't make won't be finished: let the next move ask afresh.
        if (raycaster.busy) { raycaster.cancel(); if (!interacting) { restartCamera(); } }
    }
}

// Draw what has accumulated. Rows with no samples yet keep the previous image, so moving the
// camera or editing replaces the picture progressively rather than flashing to black.
function draw() {
    requestAnimationFrame(draw);
    if (!dirty || !encoder || !sums || gpu) { return; }
    dirty = false;
    const averaged = new Float32Array(sums.length);
    const row = pw * 3;
    for (let y = 0; y < ph; y++) {
        const n = rowSamples[y];
        if (n === 0) { continue; }
        const scale = 1 / n;
        for (let i = y * row, end = i + row; i < end; i++) { averaged[i] = sums[i] * scale; }
    }
    let rgba;
    try {
        rgba = encoder.encode(averaged, 1, doc.output && typeof doc.output === 'object' ? doc.output : null);
    } catch (e) {
        // Bad output settings; the workers report the same error. Start a new encoder.
        encoder = null;
        instantiate().then(r => { encoder = r; });
        return;
    }
    for (let y = 0; y < ph; y++) {
        if (rowSamples[y] === 0) { continue; }
        const a = y * pw * 4;
        image.data.set(rgba.subarray(a, a + pw * 4), a);
    }
    ctx.putImageData(image, 0, 0);
    updateStatus();
}

function updateStatus() {
    let text;
    if (stats.built < workers.length && !stats.rendering) {
        text = `Building scene… (${stats.built}/${workers.length} workers)${worldNote ? ' · ' + worldNote : ''}`;
    } else {
        let samples = Infinity;
        for (const n of rowSamples) { samples = Math.min(samples, n); }
        const seconds = (performance.now() - stats.since) / 1000;
        const rate = seconds > 0 ? stats.rays / seconds : 0;
        const farm = servers.length
            ? ` + ${servers.length} server${servers.length > 1 ? 's' : ''} (${servers.reduce((n, s) => n + s.threads, 0)} threads, ${stats.serverLayers} layers)`
            : '';
        const ready = Math.min(stats.built, workers.length);
        const local = ready < workers.length
            ? `${ready} of ${workers.length} workers ready, the rest building`
            : `${formatCount(rate)} rays/s in the browser · built in ${formatMs(stats.buildMs)} · ${workers.length} workers`;
        const why = gpuWhyNot && rendererChoice() !== 'cpu' ? ` · not on the GPU: ${gpuWhyNot}` : '';
        text = `${pw}×${ph} · ${samples} samples/pixel · ${local}${farm}${why}`;
    }
    $('status').textContent = text;
}

const formatCount = v => v >= 1e6 ? (v / 1e6).toFixed(2) + 'M' : v >= 1e3 ? (v / 1e3).toFixed(0) + 'K' : v.toFixed(0);
const formatMs = v => v >= 1000 ? (v / 1000).toFixed(1) + ' s' : Math.round(v) + ' ms';

function showError(message) {
    $('error').hidden = !message;
    $('error').textContent = message ?? '';
    if (message) { $('status').textContent = 'Scene error'; }
}

// ---------------------------------------------------------------------------------------
// Camera controls

const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
const add = (a, b) => [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
const mul = (a, s) => [a[0] * s, a[1] * s, a[2] * s];
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const len = a => Math.hypot(a[0], a[1], a[2]);
const unit = a => mul(a, 1 / (len(a) || 1));
// Rotate v about unit axis k by angle t (Rodrigues' formula).
const rotate = (v, k, t) => add(add(mul(v, Math.cos(t)), mul(cross(k, v), Math.sin(t))), mul(k, dot(k, v) * (1 - Math.cos(t))));
const round = v => v.map(x => Math.round(x * 1e4) / 1e4);
const isVec3 = v => Array.isArray(v) && v.length === 3 && v.every(x => typeof x === 'number');

function cameraFrame() {
    const c = doc.camera;
    if (!c || !isVec3(c.location) || !isVec3(c.lookat)) { return null; }
    const up = unit(isVec3(c.up) ? c.up : [0, 1, 0]);
    const offset = sub(c.location, c.lookat);
    const forward = unit(mul(offset, -1));
    const right = unit(cross(forward, up));
    return { c, up, offset, forward, right, camUp: cross(right, forward), dist: len(offset) };
}

function orbit(dx, dy) {
    const f = cameraFrame();
    if (!f) { return; }
    let offset = rotate(f.offset, f.up, -dx * 0.008);
    // Tilt about the horizontal axis, stopping short of looking straight along `up`.
    const right = unit(cross(mul(offset, -1), f.up));
    const tilted = rotate(offset, right, -dy * 0.008);
    const cos = dot(unit(tilted), f.up);
    if (Math.abs(cos) < 0.995) { offset = tilted; }
    f.c.location = round(add(f.c.lookat, offset));
    cameraChanged();
}

function pan(dx, dy) {
    const f = cameraFrame();
    if (!f) { return; }
    const move = add(mul(f.right, -dx * f.dist * 0.0015), mul(f.camUp, dy * f.dist * 0.0015));
    f.c.location = round(add(f.c.location, move));
    f.c.lookat = round(add(f.c.lookat, move));
    cameraChanged();
}

function dolly(amount) {
    const f = cameraFrame();
    if (!f) { return; }
    f.c.location = round(add(f.c.lookat, mul(f.offset, Math.exp(amount))));
    cameraChanged();
}

function cameraChanged() {
    moveCamera();
    syncJsonText();
    if (selection[0] === 'camera' && !$('inspector').contains(document.activeElement)) { renderInspector(); }
}

let drag = null;
canvas.addEventListener('pointerdown', e => {
    canvas.setPointerCapture(e.pointerId);
    drag = { x: e.clientX, y: e.clientY, moved: 0, pan: e.shiftKey || e.button !== 0 };
    canvas.classList.add('dragging');
});
canvas.addEventListener('pointermove', e => {
    if (!drag) { return; }
    const dx = e.clientX - drag.x, dy = e.clientY - drag.y;
    drag.x = e.clientX; drag.y = e.clientY;
    drag.moved += Math.abs(dx) + Math.abs(dy);
    if (drag.moved < 4) { return; }
    if (drag.pan) { pan(dx, dy); } else { orbit(dx, dy); }
});
canvas.addEventListener('pointerup', e => {
    canvas.classList.remove('dragging');
    const clicked = drag && drag.moved < 4;
    drag = null;
    if (clicked) { pickAt(e); } else { endInteraction(); }
});
canvas.addEventListener('pointercancel', () => { drag = null; canvas.classList.remove('dragging'); endInteraction(); });
canvas.addEventListener('contextmenu', e => e.preventDefault());
canvas.addEventListener('wheel', e => { e.preventDefault(); dolly(Math.sign(e.deltaY) * 0.08); }, { passive: false });
canvas.tabIndex = 0;
canvas.setAttribute('aria-label', 'Preview. Arrow keys orbit, plus and minus zoom.');
canvas.addEventListener('keydown', e => {
    const step = 12;
    const keys = {
        ArrowLeft: () => orbit(-step, 0), ArrowRight: () => orbit(step, 0),
        ArrowUp: () => orbit(0, -step), ArrowDown: () => orbit(0, step),
        '+': () => dolly(-0.08), '=': () => dolly(-0.08), '-': () => dolly(0.08),
    };
    if (keys[e.key]) { e.preventDefault(); keys[e.key](); }
});

// Select the object under the pointer. A worker answers, as it has the built scene.
function pickAt(e) {
    const box = canvas.getBoundingClientRect();
    // The canvas is letterboxed inside its box (object-fit: contain).
    const scale = Math.min(box.width / pw, box.height / ph);
    const x = (e.clientX - box.left - (box.width - pw * scale) / 2) / scale;
    const y = (e.clientY - box.top - (box.height - ph * scale) / 2) / scale;
    if (x < 0 || y < 0 || x >= pw || y >= ph || !workers.length) { return; }
    const id = ++pickId;
    picks.set(id, index => { if (index >= 0 && doc.objects?.[index]) { select(['objects', index]); } });
    workers[0].postMessage({ type: 'pick', id, x, y });
}

// ---------------------------------------------------------------------------------------
// Outline

function describe(section, key, value) {
    if (section === 'lights') { return [`Light ${key + 1}`, 'point']; }
    if (section === 'objects') {
        const name = value?.material ?? value?.medium ?? value?.src?.split('/').pop() ?? '';
        return [`${value?.type ?? 'object'}${name ? ' · ' + name : ''}`, `#${key}`];
    }
    return [String(key), value?.type ?? ''];
}

function renderOutline() {
    const list = $('outline');
    list.replaceChildren();
    const item = (path, name, kind) => {
        const li = document.createElement('li');
        const b = document.createElement('button');
        b.type = 'button';
        b.innerHTML = '<span class="name"></span><span class="kind"></span>';
        b.firstChild.textContent = name;
        b.lastChild.textContent = kind;
        if (JSON.stringify(path) === JSON.stringify(selection)) { b.setAttribute('aria-current', 'true'); }
        b.addEventListener('click', () => select(path));
        li.append(b);
        list.append(li);
    };
    item(['settings'], 'Render settings', '');
    if (doc.camera) { item(['camera'], 'Camera', ''); }
    if (doc.sun && typeof doc.sun === 'object') { item(['sun'], 'Sun', ''); }
    item(['output'], 'Output', '');
    for (const [section, title] of Object.entries(LIST_SECTIONS)) {
        const group = doc[section];
        if (!group || typeof group !== 'object' || Object.keys(group).length === 0) { continue; }
        const head = document.createElement('li');
        head.className = 'group';
        head.textContent = title;
        list.append(head);
        for (const key of Object.keys(group)) {
            const k = Array.isArray(group) ? Number(key) : key;
            item([section, k], ...describe(section, k, group[k]));
        }
    }
}

function select(path) {
    selection = path;
    renderOutline();
    renderInspector();
    $('outline').querySelector('[aria-current]')?.scrollIntoView({ block: 'nearest' });
}

// ---------------------------------------------------------------------------------------
// Properties
//
// The fields shown for a node come from the schema: every field its type accepts, in the
// schema's order, whether or not the scene file sets it. A field the file doesn't set shows
// its default, dimmed; editing it writes the key, and its reset button removes the key again.
// Keys in the file that the schema doesn't know are listed after, so nothing is hidden.

const COLOR_KEYS = /colou?r|albedo|reflective|pigment|attenuate|background|bottom|top/i;
const REFERENCES = { material: 'material', m1: 'material', m2: 'material', base_material: 'material', medium: 'medium' };
const isNumbers = (v, n) => Array.isArray(v) && v.length === n && v.every(x => typeof x === 'number');

// What the schema says about the node at `path`.
function nodeSchema(path, node) {
    const [section] = path;
    const sections = schema.sections ?? {};
    const typed = (category, common) => {
        const entry = schema[category]?.[node?.type];
        return { category, entry, fields: [...(entry?.fields ?? []), ...(common ? sections.object_common?.fields ?? [] : [])] };
    };
    if (section === 'settings') { return { fields: sections.settings?.fields ?? [], doc: sections.settings?.doc }; }
    if (section === 'objects') { return typed('objects', true); }
    if (section === 'geometries') { return typed('objects', false); }
    if (section === 'materials') { return typed('materials', false); }
    if (section === 'media') { return typed('media', false); }
    const name = section === 'lights' ? 'light' : section;
    return { fields: sections[name]?.fields ?? [], doc: sections[name]?.doc };
}

// The kind to edit a value as when the schema has nothing to say about its key.
function guessKind(key, value) {
    if (typeof value === 'number') { return 'number'; }
    if (typeof value === 'boolean') { return 'boolean'; }
    if (typeof value === 'string') { return REFERENCES[key] ?? 'string'; }
    if (isNumbers(value, 3)) { return COLOR_KEYS.test(key) ? 'color' : 'vec3'; }
    if (isNumbers(value, 2)) { return 'vec2'; }
    return 'json';
}

function renderInspector() {
    const form = $('inspector');
    form.replaceChildren();
    const isItem = selection.length === 2;
    // The output settings can be edited before the file has any: the object is made on the
    // first edit.
    const creatable = selection.length === 1 && selection[0] === 'output';
    const node = nodeAt(selection);
    $('delete').hidden = !isItem;
    $('duplicate').hidden = !isItem;
    $('inspector-title').textContent = selection[0] === 'settings' ? 'Render settings'
        : selection.length === 1 ? selection[0][0].toUpperCase() + selection[0].slice(1)
        : isItem ? describe(selection[0], selection[1], node)[0] : 'Properties';
    if ((!node || typeof node !== 'object') && !creatable) {
        form.innerHTML = '<p class="empty">Nothing selected.</p>';
        return;
    }
    const ref = {
        get: () => nodeAt(selection),
        ensure: () => nodeAt(selection) ?? (doc[selection[0]] = {}),
    };
    const ctx = { camera: selection[0] === 'camera' };
    const info = nodeSchema(selection, node);
    const about = info.entry?.doc ?? info.doc;
    if (about) {
        const p = document.createElement('p');
        p.className = 'about';
        p.textContent = about;
        form.append(p);
    }
    if (info.category) { form.append(typeRow(ref, info.category, () => { renderOutline(); renderInspector(); })); }
    const hidden = selection[0] === 'settings' ? [...SECTIONS, 'type'] : ['type'];
    renderFields(form, ref, info.fields, ctx, hidden);
}

// Rows for `fields` of the object `ref` refers to, then rows for its other keys.
function renderFields(container, ref, fields, ctx, hidden = ['type']) {
    for (const f of fields) { container.append(fieldRow(ref, f, ctx)); }
    const known = new Set(fields.map(f => f.name));
    const node = ref.get();
    const extras = Object.keys(node && typeof node === 'object' ? node : {}).filter(k => !known.has(k) && !hidden.includes(k));
    if (extras.length && fields.length) {
        const p = document.createElement('p');
        p.className = 'group-label';
        p.textContent = 'Other keys in the file';
        container.append(p);
    }
    for (const key of extras) {
        container.append(fieldRow(ref, { name: key, kind: guessKind(key, node[key]), extra: true }, ctx));
    }
}

// The row choosing a node's type, from the types the schema has for its category.
function typeRow(ref, category, changed) {
    const row = document.createElement('div');
    row.className = 'field';
    const label = document.createElement('label');
    label.textContent = 'type';
    const inputs = document.createElement('div');
    inputs.className = 'inputs';
    const select = typeSelect(category, ref.get()?.type);
    select.addEventListener('change', () => {
        retype(ref.ensure(), category, select.value);
        edited(false);
        changed();
    });
    label.htmlFor = select.id = `f-type-${++fieldId}`;
    inputs.append(select);
    row.append(label, inputs);
    return row;
}

// Change a node's type, keeping the keys it has and giving it the new type's required
// fields, from that type's example, where it lacks them.
function retype(node, category, type) {
    node.type = type;
    const entry = schema[category]?.[type];
    const example = instanceOf(category, type);
    for (const f of entry?.fields ?? []) {
        if (f.required && node[f.name] === undefined && example[f.name] !== undefined) { node[f.name] = example[f.name]; }
    }
}

// A select of a category's types, grouped as the schema groups them.
function typeSelect(category, current, placeholder) {
    const select = document.createElement('select');
    if (placeholder) { select.append(new Option(placeholder, '')); }
    const groups = new Map();
    for (const [type, entry] of Object.entries(schema[category] ?? {})) {
        const g = entry.group ?? '';
        if (!groups.has(g)) { groups.set(g, []); }
        groups.get(g).push([type, entry]);
    }
    for (const [g, list] of groups) {
        const parent = g ? select.appendChild(Object.assign(document.createElement('optgroup'), { label: g })) : select;
        for (const [type, entry] of list) { parent.append(new Option(`${entry.label} (${type})`, type)); }
    }
    if (current !== undefined && !schema[category]?.[current]) { select.append(new Option(String(current), current)); }
    if (current !== undefined) { select.value = current; }
    return select;
}

let fieldId = 0;

// One field of the object `ref` refers to: a label, its editing controls, and a reset button
// when the file sets it.
function fieldRow(ref, f, ctx) {
    const key = f.name;
    const row = document.createElement('div');
    const id = `f-${key}-${++fieldId}`;
    const label = document.createElement('label');
    label.textContent = key + (f.required ? ' *' : '');
    label.title = [f.doc, f.required ? 'Required.' : '', f.min !== undefined ? `Minimum ${f.min}.` : '', f.max !== undefined ? `Maximum ${f.max}.` : '']
        .filter(Boolean).join(' ') || key;
    label.htmlFor = id;
    const inputs = document.createElement('div');
    inputs.className = 'inputs';

    const present = () => ref.get()?.[key] !== undefined;
    const current = () => (present() ? ref.get()[key] : f.default);
    const mark = () => { row.className = 'field' + (present() ? '' : ' unset') + (nested ? ' nested' : ''); reset.hidden = !present() || Boolean(f.required); };
    const set = v => { ref.ensure()[key] = v; mark(); edited(ctx.camera); };
    // The value itself as something fields can be read from and written to.
    const slot = { get: () => ref.get()?.[key], set };

    const reset = document.createElement('button');
    reset.type = 'button';
    reset.className = 'reset';
    reset.textContent = '×';
    reset.title = f.extra ? `Remove ${key}` : `Remove ${key}: use the default`;
    reset.setAttribute('aria-label', reset.title);
    reset.addEventListener('click', () => {
        delete ref.get()[key];
        edited(ctx.camera);
        row.replaceWith(f.extra ? '' : fieldRow(ref, f, ctx));
    });

    const value = current();
    let kind = f.kind;
    // A value of another shape than its kind expects (a "$variable", a colour by name) is
    // edited as text or JSON rather than lost.
    if (value !== undefined && value !== null) {
        const fits = {
            number: typeof value === 'number', integer: typeof value === 'number', boolean: typeof value === 'boolean',
            vec2: isNumbers(value, 2), vec3: isNumbers(value, 3), color: isNumbers(value, 3),
            enum: typeof value === 'string', material: typeof value === 'string', medium: typeof value === 'string',
            string: typeof value === 'string', path: typeof value === 'string', expression: typeof value === 'string',
            object: typeof value === 'object' && !Array.isArray(value), shapes: Array.isArray(value),
            shape: typeof value === 'string' || (typeof value === 'object' && !Array.isArray(value)),
        }[kind];
        if (fits === false) { kind = typeof value === 'string' ? 'string' : 'json'; }
    }
    const nested = kind === 'object' || kind === 'shape' || kind === 'shapes' || kind === 'geometry';

    const number = (get, put, name, integer) => {
        const input = document.createElement('input');
        input.type = 'number'; input.step = integer ? '1' : 'any';
        const v = get();
        input.value = v ?? '';
        if (v === undefined || v === null) { input.placeholder = 'auto'; }
        if (f.min !== undefined) { input.min = f.min; }
        if (f.max !== undefined) { input.max = f.max; }
        input.setAttribute('aria-label', name);
        input.addEventListener('input', () => {
            const n = input.valueAsNumber;
            if (Number.isFinite(n)) { put(integer ? Math.round(n) : n); }
        });
        return input;
    };

    if (kind === 'number' || kind === 'integer') {
        const input = number(current, set, key, kind === 'integer');
        input.id = id;
        inputs.append(input);
    } else if (kind === 'boolean') {
        const input = document.createElement('input');
        input.type = 'checkbox'; input.checked = Boolean(value); input.id = id;
        input.addEventListener('change', () => set(input.checked));
        inputs.append(input);
    } else if (kind === 'enum' || kind === 'material' || kind === 'medium') {
        const input = document.createElement('select');
        input.id = id;
        const names = kind === 'enum' ? f.options ?? [] : Object.keys(doc[kind === 'material' ? 'materials' : 'media'] ?? {});
        if (value === undefined || value === null) { input.append(new Option(kind === 'enum' ? '(default)' : '(none)', '')); }
        for (const name of value === undefined || value === null || names.includes(value) ? names : [value, ...names]) {
            input.append(new Option(name, name));
        }
        input.value = value ?? '';
        input.addEventListener('change', () => { if (input.value !== '') { set(input.value); renderOutline(); } });
        inputs.append(input);
    } else if (kind === 'string' || kind === 'path' || kind === 'expression') {
        const input = document.createElement('input');
        input.type = 'text'; input.value = value ?? ''; input.id = id;
        input.spellcheck = false;
        input.addEventListener('change', () => { set(input.value); renderOutline(); });
        inputs.append(input);
    } else if (kind === 'vec2' || kind === 'vec3' || kind === 'color') {
        const n = kind === 'vec2' ? 2 : 3;
        // Editing one part of an unset vector writes the whole vector, from its default.
        const whole = () => (present() ? ref.get()[key] : Array.isArray(f.default) ? [...f.default] : new Array(n).fill(0));
        let swatch = null;
        const parts = Array.from({ length: n }, (_, i) => number(() => current()?.[i], v => {
            const next = whole();
            next[i] = v;
            if (swatch) { swatch.value = toHex(next); }
            set(next);
        }, `${key} ${'xyz'[i]}`));
        parts[0].id = id;
        if (kind === 'color' && (value ?? [0, 0, 0]).every(x => x >= 0 && x <= 1)) {
            swatch = document.createElement('input');
            swatch.type = 'color'; swatch.value = toHex(value ?? [0, 0, 0]);
            swatch.setAttribute('aria-label', `${key} colour`);
            swatch.addEventListener('input', () => {
                const next = fromHex(swatch.value);
                parts.forEach((p, i) => { p.value = next[i]; });
                set(next);
            });
        }
        inputs.append(...parts, ...(swatch ? [swatch] : []));
    } else if (kind === 'object') {
        // A nested object: its own fields, folded away until wanted.
        const child = { get: slot.get, ensure: () => { if (!slot.get() || typeof slot.get() !== 'object') { set({}); } return slot.get(); } };
        const details = fold(id, present() ? 'set' : 'defaults');
        renderFields(details, child, f.fields ?? [], ctx);
        inputs.append(details);
    } else if (kind === 'shape' || kind === 'geometry') {
        inputs.append(shapeEditor(slot, ctx, id, () => row.replaceWith(fieldRow(ref, f, ctx))));
    } else if (kind === 'shapes') {
        const list = document.createElement('div');
        list.className = 'shape-list';
        const again = () => row.replaceWith(fieldRow(ref, f, ctx));
        (value ?? []).forEach((_, i) => {
            const item = { get: () => slot.get()?.[i], set: v => { slot.get()[i] = v; edited(ctx.camera); } };
            const editor = shapeEditor(item, ctx, `${id}-${i}`, again, () => { slot.get().splice(i, 1); edited(ctx.camera); again(); });
            list.append(editor);
        });
        const add = typeSelect('objects', undefined, 'Add a shape…');
        add.id = id;
        add.addEventListener('change', () => {
            if (!add.value) { return; }
            const next = [...(slot.get() ?? []), instanceOf('objects', add.value)];
            set(next);
            again();
        });
        list.append(add);
        inputs.append(list);
    } else {
        // Anything else (lists, free-form values) is edited as JSON.
        const input = document.createElement('textarea');
        input.id = id; input.spellcheck = false;
        input.value = value === undefined ? '' : JSON.stringify(value, null, 1);
        input.rows = Math.min(8, Math.max(1, input.value.split('\n').length));
        input.addEventListener('change', () => {
            if (input.value.trim() === '') { return; }
            try { set(JSON.parse(input.value)); input.setCustomValidity(''); }
            catch (e) { input.setCustomValidity(e.message); input.reportValidity(); }
        });
        inputs.append(input);
    }
    row.append(label, inputs, reset);
    mark();
    return row;
}

// A fold-away container for nested fields.
function fold(id, summary) {
    const details = document.createElement('details');
    details.className = 'nested-fields';
    const s = document.createElement('summary');
    s.id = id;
    s.textContent = summary;
    details.append(s);
    return details;
}

// A nested shape: by name (an entry of "geometries") or as an object with a type of its own,
// whose fields are edited in place.
function shapeEditor(slot, ctx, id, again, remove) {
    const box = document.createElement('div');
    box.className = 'shape';
    const value = slot.get();
    const head = document.createElement('div');
    head.className = 'inputs';
    if (typeof value === 'string' || value === undefined || value === null) {
        // A named geometry, or nothing yet: choose a name or a type.
        const names = Object.keys(doc.geometries ?? {});
        const pick = typeSelect('objects', undefined, value === undefined || value === null ? 'Choose a shape…' : `"${value}" (named geometry)`);
        pick.id = id;
        if (names.length) {
            const group = Object.assign(document.createElement('optgroup'), { label: 'Named geometries' });
            for (const n of names) { group.append(new Option(n, 'name:' + n)); }
            pick.prepend(group);
            pick.prepend(pick.querySelector('option[value=""]'));
            pick.value = '';
        }
        pick.addEventListener('change', () => {
            if (!pick.value) { return; }
            slot.set(pick.value.startsWith('name:') ? pick.value.slice(5) : instanceOf('objects', pick.value));
            again();
        });
        head.append(pick);
        box.append(head);
    } else {
        const ref = { get: slot.get, ensure: slot.get };
        const type = typeSelect('objects', value.type);
        type.id = id;
        type.addEventListener('change', () => { retype(slot.get(), 'objects', type.value); edited(ctx.camera); again(); });
        head.append(type);
        const details = fold(`${id}-fields`, 'fields');
        const entry = schema.objects?.[value.type];
        renderFields(details, ref, [...(entry?.fields ?? []), ...(schema.sections?.object_common?.fields ?? [])], ctx);
        box.append(head, details);
    }
    if (remove) {
        const b = document.createElement('button');
        b.type = 'button'; b.className = 'reset'; b.textContent = '×';
        b.title = 'Remove this shape'; b.setAttribute('aria-label', b.title);
        b.addEventListener('click', remove);
        head.append(b);
    }
    return box;
}

// Colour swatches show a linear value through the sRGB curve, as the render does.
const toSrgb = v => v <= 0.0031308 ? 12.92 * v : 1.055 * Math.pow(v, 1 / 2.4) - 0.055;
const toLinear = v => v <= 0.04045 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
const toHex = c => '#' + c.map(v => Math.round(toSrgb(Math.min(1, Math.max(0, v))) * 255).toString(16).padStart(2, '0')).join('');
const fromHex = h => [1, 3, 5].map(i => Math.round(toLinear(parseInt(h.slice(i, i + 2), 16) / 255) * 1000) / 1000);

// The document changed through the property fields or the outline.
function edited(cameraOnly) {
    syncJsonText();
    if (cameraOnly) { restartCamera(); } else { scheduleScene(); }
}

$('delete').addEventListener('click', () => {
    const [section, key] = selection;
    if (Array.isArray(doc[section])) { doc[section].splice(key, 1); } else { delete doc[section][key]; }
    select(['settings']);
    edited(false);
});

$('duplicate').addEventListener('click', () => {
    const [section, key] = selection;
    const copy = structuredClone(doc[section][key]);
    if (Array.isArray(doc[section])) {
        if (isVec3(copy.location)) { copy.location = [copy.location[0] + 1, copy.location[1], copy.location[2]]; }
        doc[section].push(copy);
        select([section, doc[section].length - 1]);
    } else {
        const name = uniqueName(doc[section], key);
        doc[section][name] = copy;
        select([section, name]);
    }
    edited(false);
});

// A sun follows the skysphere's sun; without a skysphere it needs a direction of its own.
function sunFor(sun) {
    return doc.objects?.some(o => o?.type === 'skysphere') ? sun : { ...sun, direction: [1, 2, 1] };
}

function uniqueName(group, base) {
    const stem = String(base).replace(/_\d+$/, '');
    if (!(stem in group)) { return stem; }
    for (let i = 2; ; i++) {
        if (!(`${stem}_${i}` in group)) { return `${stem}_${i}`; }
    }
}

// A new instance of a type: the schema's example, with the material and medium it names
// (the schema's examples call them "M" and "MM") pointed at ones this scene has.
function instanceOf(category, type) {
    const example = structuredClone(schema[category]?.[type]?.example ?? { type });
    return adopt(example);
}

function adopt(value) {
    if (value === 'M') {
        doc.materials ??= {};
        const first = Object.keys(doc.materials)[0];
        if (first) { return first; }
        doc.materials.M = { type: 'lambertian', albedo: [0.8, 0.8, 0.8] };
        return 'M';
    }
    if (value === 'MM') {
        doc.media ??= {};
        const first = Object.keys(doc.media)[0];
        if (first) { return first; }
        doc.media.MM = { type: 'solid', material: adopt('M') };
        return 'MM';
    }
    if (Array.isArray(value)) { return value.map(adopt); }
    if (value && typeof value === 'object') {
        for (const k of Object.keys(value)) { value[k] = adopt(value[k]); }
    }
    return value;
}

// The Add menu: every type the schema has, by group, then the scene's other parts.
function buildAddMenu() {
    const add = $('add');
    add.replaceChildren(new Option('Add…', ''));
    const group = label => add.appendChild(Object.assign(document.createElement('optgroup'), { label }));
    const groups = new Map();
    for (const [type, entry] of Object.entries(schema.objects ?? {})) {
        const g = entry.group ?? 'Other';
        if (!groups.has(g)) { groups.set(g, group(g)); }
        groups.get(g).append(new Option(entry.label, `objects:${type}`));
    }
    const extras = group('Arrangements');
    for (const name of Object.keys(EXTRAS)) { extras.append(new Option(name, `extra:${name}`)); }
    const lights = group('Lights');
    lights.append(new Option('Sun', 'sun'), new Option('Point light', 'light'));
    for (const [category, title] of [['materials', 'Materials'], ['media', 'Media']]) {
        const g = group(title);
        for (const [type, entry] of Object.entries(schema[category] ?? {})) { g.append(new Option(entry.label, `${category}:${type}`)); }
    }
}

$('add').addEventListener('change', () => {
    const [kind, name] = $('add').value.split(/:(.*)/);
    $('add').value = '';
    if (!kind) { return; }
    if (kind === 'sun') {
        doc.sun = doc.sun && typeof doc.sun === 'object' ? doc.sun : sunFor({ intensity: 3 });
        select(['sun']);
    } else if (kind === 'light') {
        (doc.lights ??= []).push({ location: [0, 10, 5], intensity: 300, color: [1, 1, 1] });
        select(['lights', doc.lights.length - 1]);
    } else if (kind === 'materials' || kind === 'media') {
        doc[kind] ??= {};
        const key = uniqueName(doc[kind], name.replace(/[^a-z0-9]+/gi, '_').toUpperCase());
        // Named before its example is adopted, so a material it refers to isn't itself.
        doc[kind][key] = {};
        doc[kind][key] = instanceOf(kind, name);
        select([kind, key]);
    } else {
        const value = kind === 'extra' ? adopt(EXTRAS[name]()) : instanceOf('objects', name);
        // What the type can't be seen without (clouds need a sun to light them, and a sky).
        const needs = schema.objects?.[value.type]?.needs ?? [];
        doc.objects ??= [];
        if (needs.includes('skysphere') && !doc.objects.some(o => o?.type === 'skysphere')) { doc.objects.push({ type: 'skysphere' }); }
        if (needs.includes('sun') && !doc.sun) { doc.sun = sunFor({ intensity: 3 }); }
        doc.objects.push(value);
        select(['objects', doc.objects.length - 1]);
    }
    edited(false);
});

// ---------------------------------------------------------------------------------------
// The scene file as text

// JSON indented by two spaces, but with lists of plain numbers (vectors, colours) on one line.
function formatScene(value, indent = '') {
    if (Array.isArray(value)) {
        if (value.every(v => v === null || typeof v !== 'object')) { return '[' + value.map(v => JSON.stringify(v)).join(', ') + ']'; }
        return '[\n' + value.map(v => indent + '  ' + formatScene(v, indent + '  ')).join(',\n') + '\n' + indent + ']';
    }
    if (value && typeof value === 'object') {
        const keys = Object.keys(value).filter(k => value[k] !== undefined);
        if (keys.length === 0) { return '{}'; }
        return '{\n' + keys.map(k => `${indent}  ${JSON.stringify(k)}: ${formatScene(value[k], indent + '  ')}`).join(',\n') + '\n' + indent + '}';
    }
    return JSON.stringify(value);
}

const jsonText = $('json');

function syncJsonText() {
    if (document.activeElement !== jsonText) { jsonText.value = formatScene(doc); }
    setJsonState('');
}

function setJsonState(message) {
    $('json-state').textContent = message;
    $('json-state').classList.toggle('bad', Boolean(message));
}

let jsonTimer = 0;
jsonText.addEventListener('input', () => {
    clearTimeout(jsonTimer);
    jsonTimer = setTimeout(() => {
        let parsed;
        try {
            parsed = JSON.parse(jsonText.value);
            if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) { throw new Error('A scene is a JSON object'); }
        } catch (e) {
            setJsonState(e.message.replace(/^JSON\.parse: /, ''));
            return;
        }
        setJsonState('');
        doc = parsed;
        if (nodeAt(selection) === undefined) { selection = ['settings']; }
        renderOutline();
        renderInspector();
        scheduleScene();
    }, 300);
});
jsonText.addEventListener('blur', () => { if (!$('json-state').textContent) { syncJsonText(); } });

function setDocument(next) {
    doc = next;
    selection = doc.camera ? ['camera'] : ['settings'];
    jsonText.value = formatScene(doc);
    setJsonState('');
    renderOutline();
    renderInspector();
    restartScene();
}

// ---------------------------------------------------------------------------------------
// Header controls

$('scene-picker').append(new Option('Starter scene', ''));
for (const path of SCENES) { $('scene-picker').append(new Option(path.split('/').pop().replace('.json', ''), path)); }
$('scene-picker').addEventListener('change', async () => {
    const path = $('scene-picker').value;
    if (!path) { setDocument(structuredClone(STARTER)); return; }
    try {
        const response = await fetch(new URL('../' + path, location.href));
        if (!response.ok) { throw new Error(`Can't load ${path} (${response.status})`); }
        setDocument(JSON.parse(await response.text()));
    } catch (e) {
        showError(e.message);
    }
});

$('preview-size').addEventListener('change', restartScene);

try { $('renderer').value = localStorage.getItem('rays-renderer') ?? 'auto'; } catch (e) { /* no storage: the default */ }
if (!$('renderer').value) { $('renderer').value = 'auto'; }
$('renderer').addEventListener('change', () => {
    try { localStorage.setItem('rays-renderer', rendererChoice()); } catch (e) { /* not kept, then */ }
    gpuWhyNot = '';
    restartScene();
});

$('servers').addEventListener('click', () => {
    const current = servers.map(s => s.url).filter(u => u !== location.origin).join(', ');
    const answer = prompt('Render servers to share the work with (addresses of machines running "rays serve", separated by commas).\n' +
        'The server this page came from, if any, is always used.', current);
    if (answer !== null) { setServers(answer.split(',').map(u => u.trim()).filter(Boolean)); }
});

$('download').addEventListener('click', () => {
    const a = document.createElement('a');
    a.href = URL.createObjectURL(new Blob([formatScene(doc) + '\n'], { type: 'application/json' }));
    a.download = ($('scene-picker').value.split('/').pop() || 'scene.json');
    a.click();
    URL.revokeObjectURL(a.href);
});

$('save-image').addEventListener('click', () => {
    // The preview as it stands: at preview size, with the samples gathered so far.
    canvas.toBlob(blob => {
        const a = document.createElement('a');
        a.href = URL.createObjectURL(blob);
        a.download = ($('scene-picker').value.split('/').pop() || 'scene.json').replace(/\.json$/, '') + '.png';
        a.click();
        URL.revokeObjectURL(a.href);
    }, 'image/png');
});

// The sidebar shows the outline and properties, or the scene file's text.
function showTab(name) {
    for (const tab of ['outline', 'json']) {
        $(`tab-${tab}`).setAttribute('aria-selected', String(tab === name));
        $(`${tab}-view`).hidden = tab !== name;
    }
    if (name === 'json') { syncJsonText(); }
}
// The page shows the scene's configuration (with the picture small beside it) or the render
// alone. The render doesn't stop or start with them: it follows the scene, whichever is shown.
function showPage(name) {
    document.body.dataset.page = name;
    for (const page of ['scene', 'render']) { $(`page-${page}`).setAttribute('aria-selected', String(page === name)); }
    try { localStorage.setItem('rays-page', name); } catch (e) { /* not kept, then */ }
}
$('page-scene').addEventListener('click', () => showPage('scene'));
$('page-render').addEventListener('click', () => showPage('render'));
{
    let page = new URLSearchParams(location.search).get('page');
    try { page ??= localStorage.getItem('rays-page'); } catch (e) { /* no storage: the default */ }
    showPage(page === 'render' ? 'render' : 'scene');
}
$('tab-outline').addEventListener('click', () => showTab('outline'));
$('tab-json').addEventListener('click', () => showTab('json'));

// ---------------------------------------------------------------------------------------
// Start

async function start() {
    renderOutline();
    renderInspector();
    jsonText.value = formatScene(doc);
    $('status').textContent = 'Loading renderer…';
    try {
        encoder = await instantiate();
        schema = encoder.schema();
        buildAddMenu();
        renderInspector();
    } catch (e) {
        showError(e.message);
        return;
    }
    try {
        gpuAdapter = Boolean(navigator.gpu && await navigator.gpu.requestAdapter());
    } catch (e) {
        gpuAdapter = false;
    }
    gpuWhyNot = navigator.gpu ? (gpuAdapter ? '' : 'the browser offered no GPU adapter') : 'this browser has no WebGPU';
    for (let index = 0; index < workerCount; index++) { workers.push(spawnWorker(index)); }
    await findServers();
    restartScene();
    requestAnimationFrame(draw);
}

// For debugging and tests.
window.rays = { get doc() { return doc; }, get gpu() { return gpu; }, get gpuWhyNot() { return gpuWhyNot; }, get servers() { return servers; }, get schema() { return schema; }, get interacting() { return interacting || raycaster.busy; }, get stats() { return stats; }, get rowSamples() { return rowSamples; }, select };

start();
