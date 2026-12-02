import { i18n } from '@lingui/core';
import { REVISION } from 'three';

import { decodeMapScene } from '/src/data/mapSceneBinary.ts';
import { readPlayerKit, readSkinnedModel } from '/src/data/playerAssetBinary.ts';
import { decodeReplayBinary } from '/src/data/replayBinary.ts';
import { Scene3DRenderer } from '/src/domain/scene3d/Scene3DRenderer.ts';

const canvas = document.querySelector('#replay');
const status = document.querySelector('#status');
const params = new URLSearchParams(location.search);
const configUrl = params.get('config');
const localHost = params.has('host');
const nextFrame = () => new Promise(resolve => requestAnimationFrame(resolve));

async function fetchLocal(url, type) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`Could not load fixture (HTTP ${response.status})`);
  return response[type]();
}

function summarize(values) {
  const sorted = values.filter(value => value !== null).sort((a, b) => a - b);
  if (sorted.length === 0) return null;
  const percentile = fraction => {
    const index = (sorted.length - 1) * fraction;
    const lower = Math.floor(index);
    return sorted[lower] + (sorted[Math.ceil(index)] - sorted[lower]) * (index - lower);
  };
  return { count: sorted.length, min: sorted[0], p50: percentile(0.5), p95: percentile(0.95), max: sorted.at(-1) };
}

function orbitCamera(camera, [centerX, centerY], angle) {
  const { position: { x, y, z }, quaternion: [qx, qy, qz, qw], fov } = camera;
  const s = Math.sin(angle), c = Math.cos(angle);
  const sh = Math.sin(angle / 2), ch = Math.cos(angle / 2);
  return {
    position: { x: centerX + (x - centerX) * c - (y - centerY) * s, y: centerY + (x - centerX) * s + (y - centerY) * c, z },
    quaternion: [ch * qx - sh * qy, ch * qy + sh * qx, ch * qz + sh * qw, ch * qw - sh * qz],
    fov,
  };
}

async function readModels(actors) {
  if (actors === null) return null;
  const loadModels = async (assets, kind) => new Map(await Promise.all(assets.map(async ({ key, url }) => {
    try {
      return [key, readSkinnedModel(await fetchLocal(url, 'arrayBuffer'), kind)];
    } catch (error) {
      throw new Error(`Could not load ${kind} asset ${key}. ${error.message}`, { cause: error });
    }
  })));
  const [kit, agents, weapons] = await Promise.all([
    fetchLocal(actors.kit, 'arrayBuffer').then(readPlayerKit),
    loadModels(actors.agents, 'agent'),
    loadModels(actors.weapons, 'weapon'),
  ]);
  return { kit, agents, weapons };
}

async function publish(result) {
  const response = await fetch(configUrl.replace(/\/config$/, '/result'), {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(result),
  });
  if (!response.ok) throw new Error(`Could not publish result (HTTP ${response.status})`);
}

async function prepare() {
  if (configUrl === null) throw new Error('Start the benchmark with run.mjs');
  i18n.activate('en');
  const config = await fetchLocal(configUrl, 'json');
  canvas.style.width = `${config.viewport.width}px`;
  canvas.style.height = `${config.viewport.height}px`;
  const [map, replay, models] = await Promise.all([
    fetchLocal(config.map, 'arrayBuffer').then(decodeMapScene),
    fetchLocal(config.replay, 'arrayBuffer').then(decodeReplayBinary),
    readModels(config.actors),
  ]);
  const count = config.warmup + config.samples;
  const ticks = Array.from({ length: count }, (_, index) => config.tick + config.tickStep * index);
  const tickRate = replay.fidelity.tick_rate;
  if (ticks[0] < replay.fidelity.start_tick || ticks.at(-1) > replay.fidelity.end_tick) {
    throw new Error('The warmup and measured ticks must fall inside the replay');
  }
  const cameraSample = (view, tick) => ({ ...view, tick, timeSeconds: tick / tickRate });
  const views = {
    fixed: [cameraSample(config.camera, ticks[0])],
    moving: ticks.map((tick, index) => cameraSample(
      orbitCamera(config.camera, config.orbit.target, (index - (count - 1) / 2) * config.orbit.step), tick,
    )),
  };
  let present = () => {};
  let fail = () => {};
  const scene = new Scene3DRenderer(canvas, () => {}, () => fail(new Error('WebGL context was lost')), tick => present(tick));
  try {
    if (!scene.setMap(map)) throw new Error('The GPU does not support the map textures');
    scene.setPlayerModels(models);
  } catch (error) {
    scene.dispose();
    throw error;
  }
  // Count the depth, background and color submissions made by the real renderer.
  const { renderer } = scene;
  const { info } = renderer;
  info.autoReset = false;
  const gl = renderer.getContext();
  const timer = gl.getExtension('EXT_disjoint_timer_query_webgl2');
  const debug = gl.getExtension('WEBGL_debug_renderer_info');
  const device = {
    userAgent: navigator.userAgent,
    threeRevision: REVISION,
    webglVersion: gl.getParameter(gl.VERSION),
    graphicsVendor: gl.getParameter(debug?.UNMASKED_VENDOR_WEBGL ?? gl.VENDOR),
    graphicsRenderer: gl.getParameter(debug?.UNMASKED_RENDERER_WEBGL ?? gl.RENDERER),
    timerQuery: timer !== null,
    devicePixelRatio,
    contextAttributes: gl.getContextAttributes(),
  };
  const state = {
    frames: replay.frames, heDetonations: replay.he_detonations, bulletTraces: replay.bullet_traces, tickRate, selectedPlayerId: null, mode: 'camera',
    cameraAspectRatio: config.viewport.aspect, cameraDiagnostics: null,
    showPlayers: models !== null, showUtilities: config.showUtilities, showBomb: true, cutaway: false,
  };

  function drawSequence(view, sequence, hooks) {
    let index = 0;
    return new Promise((resolve, reject) => {
      fail = reject;
      present = tick => {
        if (index >= sequence.length) return;
        try {
          if (tick !== sequence[index]) throw new Error('Presented tick differs from the benchmark schedule');
          hooks.present(index, tick);
          index += 1;
          if (index === sequence.length) resolve();
        } catch (error) { reject(error); }
      };
      scene.setState({ ...state, playing: true, tick: sequence[0], cameraSamples: [...views[view]], readTick: () => {
        if (index < sequence.length) {
          try { hooks.start(index); } catch (error) { reject(error); }
        }
        return sequence[Math.min(index, sequence.length - 1)];
      } });
    });
  }

  async function runRound(view) {
    const rows = [];
    const pending = [];
    let disjoint = false;
    let activeQuery = null;
    let cpuStart = 0;

    const poll = () => {
      if (timer === null) return;
      disjoint ||= Boolean(gl.getParameter(timer.GPU_DISJOINT_EXT));
      for (let index = pending.length - 1; index >= 0; index--) {
        const { sample, query } = pending[index];
        if (!gl.getQueryParameter(query, gl.QUERY_RESULT_AVAILABLE)) continue;
        rows[sample].gpuMs = gl.getQueryParameter(query, gl.QUERY_RESULT) / 1e6;
        gl.deleteQuery(query);
        pending.splice(index, 1);
      }
    };
    try {
      await drawSequence(view, ticks, {
        start(index) {
          info.reset();
          if (index < config.warmup) return;
          poll();
          if (timer !== null && !disjoint && pending.length < 16) {
            activeQuery = gl.createQuery();
            if (activeQuery !== null) gl.beginQuery(timer.TIME_ELAPSED_EXT, activeQuery);
          }
          cpuStart = performance.now();
        },
        present(index, tick) {
          if (index < config.warmup) return;
          const cpuMs = performance.now() - cpuStart;
          const { calls, triangles } = info.render;
          rows.push({ tick, cpuMs, gpuMs: null, draws: calls, triangles });
          if (activeQuery !== null) {
            gl.endQuery(timer.TIME_ELAPSED_EXT);
            pending.push({ sample: index - config.warmup, query: activeQuery });
            activeQuery = null;
          }
        },
      });
      for (let attempt = 0; attempt < 120 && pending.length > 0 && !disjoint; attempt++) {
        await nextFrame();
        poll();
      }
    } finally {
      if (activeQuery !== null) {
        gl.endQuery(timer.TIME_ELAPSED_EXT);
        gl.deleteQuery(activeQuery);
      }
      for (const { query } of pending) gl.deleteQuery(query);
    }
    if (disjoint) for (const row of rows) row.gpuMs = null;
    return {
      view, disjoint, rows,
      stats: Object.fromEntries(['cpuMs', 'gpuMs', 'draws', 'triangles'].map(key =>
        [key, summarize(rows.map(row => row[key]))])),
    };
  }

  async function reference(view) {
    const sequence = ticks.slice(-4);
    let capture;
    await drawSequence(view, sequence, {
      start() { info.reset(); },
      present(index, tick) {
        if (index !== sequence.length - 1) return;
        const width = gl.drawingBufferWidth, height = gl.drawingBufferHeight;
        const rgba = new Uint8Array(width * height * 4);
        gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, rgba);
        const error = gl.getError();
        if (error !== gl.NO_ERROR) throw new Error(`Reference pixel read failed with WebGL error ${error}`);
        capture = { tick, width, height, draws: info.render.calls, triangles: info.render.triangles, rgba };
      },
    });
    const { rgba, ...data } = capture;
    const digest = await crypto.subtle.digest('SHA-256', rgba);
    const sha256 = [...new Uint8Array(digest)].map(byte => byte.toString(16).padStart(2, '0')).join('');
    return { ...data, sha256 };
  }

  return async () => {
    const rounds = [];
    try {
      for (let round = 0; round < config.rounds; round++) {
        const order = round % 2 === 0 ? ['fixed', 'moving'] : ['moving', 'fixed'];
        for (const view of order) {
          status.textContent = `${config.name} · ${view} · ${round + 1}/${config.rounds}`;
          rounds.push({ round, ...await runRound(view) });
        }
      }
      const references = { fixed: await reference('fixed'), moving: await reference('moving') };
      const { map: _map, replay: _replay, actors, ...settings } = config;
      return {
        schema: 1,
        settings,
        device,
        input: { tickRate, replayFrames: replay.frames.length, mapBatches: map.batches.length,
          skyBatches: map.sky?.batches.length ?? 0, agents: actors?.agents.map(asset => asset.key) ?? [],
          weapons: actors?.weapons.map(asset => asset.key) ?? [] },
        views, ticks, rounds, references,
      };
    } finally {
      scene.dispose();
    }
  };
}

try {
  const run = await prepare();
  const execute = async () => {
    try {
      const result = await run();
      status.textContent = 'Benchmark complete';
      return result;
    } catch (error) {
      status.textContent = String(error.stack ?? error);
      throw error;
    }
  };
  let result;
  window.labRun = () => result ??= execute();
  window.labReady = true;
  if (!localHost) await publish(await window.labRun());
} catch (error) {
  window.labError = error;
  status.textContent = String(error.stack ?? error);
  if (!localHost && configUrl !== null) await publish({ error: status.textContent });
}
