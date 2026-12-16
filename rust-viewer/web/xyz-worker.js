import init, { StreamingXyz } from './pkg/atom3d.js';

const FIRST_BYTES = 64 * 1024;
const INITIAL_BYTES = 512 * 1024;
const MIN_BYTES = FIRST_BYTES;
const MAX_BYTES = 4 * 1024 * 1024;
const REPORT_INTERVAL_MS = 200;
const PARSE_TARGET_MS = 14;
const PARSE_SLOW_MS = 25;
const IO_GROWTH_LIMIT_MS = 50;

let scene;
let started = false;
let failed = false;
const timings = { ioMs: 0, parseMs: 0, sampleMs: 0, readCalls: 0 };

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
  let chunkBytes = INITIAL_BYTES;
  let lastReport = -Infinity;
  let reportedAtoms = false;
  const progress = (done, parsed) => {
    self.postMessage({
      kind: 'progress', read, size: file.size, done,
      parsed, declared: scene.declared(), bounds: scene.bounds(), ...timings,
    });
  };
  while (read < file.size && !failed) {
    const firstRead = read === 0;
    const end = Math.min(file.size, read + (firstRead ? FIRST_BYTES : chunkBytes));
    const ioStart = performance.now();
    const samplesBeforeRead = timings.sampleMs;
    const buffer = await file.slice(read, end).arrayBuffer();
    if (failed) return;
    const parseStart = performance.now();
    // A pending Blob read lets the Worker service view requests. Do not charge
    // that snapshot work twice when it ran while the read was outstanding.
    const ioElapsed = Math.max(0, parseStart - ioStart - (timings.sampleMs - samplesBeforeRead));
    timings.ioMs += ioElapsed;
    timings.readCalls += 1;
    scene.feed(new Uint8Array(buffer));
    read = end;
    const now = performance.now();
    const parseElapsed = now - parseStart;
    timings.parseMs += parseElapsed;

    if (!firstRead) {
      // Parsing is synchronous, unlike the Blob read. Keep its bursts short
      // enough for view messages, without turning a fast import into tiny reads.
      if (parseElapsed > PARSE_SLOW_MS) {
        chunkBytes = Math.max(MIN_BYTES, chunkBytes / 2);
      } else if (parseElapsed < PARSE_TARGET_MS && ioElapsed < IO_GROWTH_LIMIT_MS) {
        chunkBytes = Math.min(MAX_BYTES, chunkBytes * 2);
      }
    }

    const firstAtoms = !reportedAtoms ? scene.parsed() : 0;
    if (firstAtoms > 0 || now - lastReport >= REPORT_INTERVAL_MS) {
      reportedAtoms ||= firstAtoms > 0;
      lastReport = now;
      progress(false, firstAtoms || scene.parsed());
    }
    // The next asynchronous read already yields; no timer-clamped yield is
    // needed here. The main thread still permits only one outstanding view.
  }
  if (!failed) {
    const start = performance.now();
    scene.finish();
    timings.parseMs += performance.now() - start;
    progress(true, scene.parsed());
  }
}

self.onmessage = ({ data }) => {
  if (failed) return;
  if (data.kind === 'view') {
    if (!scene) return;
    try {
      const start = performance.now();
      const bytes = scene.snapshot(data.params);
      timings.sampleMs += performance.now() - start;
      self.postMessage({ kind: 'snapshot', seq: data.seq, bytes, sampleMs: timings.sampleMs }, [bytes.buffer]);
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
