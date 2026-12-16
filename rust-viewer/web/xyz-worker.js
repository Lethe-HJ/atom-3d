import init, { StreamingXyz } from './pkg/atom3d.js';

const FIRST_BYTES = 64 * 1024;
const CHUNK_BYTES = 512 * 1024;

let scene;
let started = false;
let failed = false;

function fail(error) {
  if (failed) return;
  failed = true;
  scene?.free();
  scene = undefined;
  self.postMessage({ kind: 'error', error: String(error) });
  self.close();
}

async function ingest(file) {
  await init();
  scene = new StreamingXyz();
  let read = 0;
  let lastReport = -Infinity;
  let sentFirstAtoms = false;
  const progress = done => {
    self.postMessage({
      kind: 'progress', read, size: file.size, done,
      parsed: scene.parsed(), declared: scene.declared(), bounds: scene.bounds(),
    });
  };
  while (read < file.size && !failed) {
    const end = Math.min(file.size, read + (read === 0 ? FIRST_BYTES : CHUNK_BYTES));
    const buffer = await file.slice(read, end).arrayBuffer();
    if (failed) return;
    scene.feed(new Uint8Array(buffer));
    read = end;
    const now = performance.now();
    const hasAtoms = scene.parsed() > 0;
    if ((!sentFirstAtoms && hasAtoms) || now - lastReport >= 80) {
      sentFirstAtoms ||= hasAtoms;
      lastReport = now;
      progress(false);
      // Let the UI ask for the next preview while the import is still running.
      await new Promise(resolve => setTimeout(resolve, 0));
    }
  }
  if (!failed) {
    scene.finish();
    progress(true);
  }
}

self.onmessage = ({ data }) => {
  if (failed) return;
  if (data.kind === 'view') {
    if (!scene) return;
    try {
      const bytes = scene.snapshot(data.params);
      self.postMessage({ kind: 'snapshot', seq: data.seq, bytes }, [bytes.buffer]);
    } catch (error) {
      fail(error);
    }
    return;
  }
  if (!started && data.kind === 'open') {
    started = true;
    ingest(data.file).catch(fail);
  }
};
