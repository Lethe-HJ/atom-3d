import {SnapshotCache} from './snapshot-cache.js';
// Browser I/O and request glue; frame indexing, parsing and sampling stay in WASM.
import init, * as capabilities from './pkg/trajectory.js';
const { BondSnapshot, StreamingXyz, TrajectoryIndexer } = capabilities;

// One compact copy during the already-required sequential scan. On macOS,
// many small seeks through Blob slices can be costlier than the decoder.
const BUFFER_MIN_BYTES = 4 * 1024 * 1024;
const BUFFER_MAX_BYTES = 128 * 1024 * 1024;
const INDEX_CHUNK = 1024 * 1024;
const FRAME_CHUNK = 512 * 1024;
const MAX_SEEK_ATOMS = 1_000_000;
const MAX_SEEK_BYTES = 32 * 1024 * 1024;
const MAX_CACHE_ATOMS = 256_000;
const MAX_CACHE_ITEMS = 2;
const MAX_CACHE_SOURCE_BYTES = 8 * 1024 * 1024;
const yieldTasks = () => new Promise(resolve => setTimeout(resolve, 0));

let source, index, extended, pending, active, displayed, sourceBytes, stopped = false;
let indexedBytes = 0;
let bondCache;
const snapshotCache=new SnapshotCache();
let cacheAtoms = 0, cacheBytes = 0;
let newest = 0;
const cache = new Map();

async function readStream(blob, burst, stop, onChunk) {
  const reader = blob.stream().getReader({mode: 'byob'});
  let buffer = new ArrayBuffer(burst);
  let seen = 0;
  try {
    while (seen < blob.size && !stop()) {
      const request = new Uint8Array(buffer, 0, Math.min(burst, blob.size - seen));
      const {value, done} = await reader.read(request);
      if (stop()) return false;
      if (done || !value?.byteLength || value.byteLength > blob.size - seen)
        throw new Error('本地轨迹字节流提前结束。');
      buffer = value.buffer;
      seen += value.byteLength;
      onChunk(value);
      await yieldTasks();
    }
    return !stop();
  } finally {
    reader.cancel().catch(() => {});
    reader.releaseLock();
  }
}

function fail(error) {
  stopped = true;
  postMessage({ kind: 'error', error: String(error) });
  close();
}

async function open(file, useExtended) {
  await init();
  source = file;
  if (file.size >= BUFFER_MIN_BYTES && file.size <= BUFFER_MAX_BYTES) {
    try { sourceBytes = new Uint8Array(file.size); }
    catch (error) { if (!(error instanceof RangeError)) throw error; }
  }
  extended = useExtended;
  index = new TrajectoryIndexer();
  let lastCount = 0, lastReport = -Infinity;
  const report = done => {
    const frames = index.frame_count();
    if (done || frames > lastCount && (lastCount === 0 || performance.now() - lastReport >= 100)) {
      lastCount = frames;
      lastReport = performance.now();
      postMessage({ kind: 'index', frames, done });
    }
  };
  const complete = await readStream(file, INDEX_CHUNK, () => stopped, bytes => {
    sourceBytes?.set(bytes, indexedBytes);
    indexedBytes += bytes.byteLength;
    index.feed(bytes);
    report(false);
  });
  if (complete) {
    index.finish();
    report(true);
  }
}

function evict(frame, entry) {
  cache.delete(frame);
  cacheAtoms -= entry.atoms;
  cacheBytes -= entry.sourceBytes;
  if (displayed !== entry) entry.scene.free();
}

function remember(frame, entry) {
  if (entry.atoms > MAX_CACHE_ATOMS || entry.sourceBytes > MAX_CACHE_SOURCE_BYTES) return;
  cache.set(frame, entry);
  cacheAtoms += entry.atoms;
  cacheBytes += entry.sourceBytes;
  for (const [which, item] of cache) {
    if (cache.size <= MAX_CACHE_ITEMS && cacheAtoms <= MAX_CACHE_ATOMS
        && cacheBytes <= MAX_CACHE_SOURCE_BYTES) break;
    evict(which, item);
  }
}

function select(message) {
  if (!displayed || displayed.generation !== message.generation || newest !== message.generation) return;
  let row = null;
  if (typeof message.fileId === 'string') {
    // Camera events reuse the full-frame identity result for this selected ID.
    // A new frame or a new pick performs one bounded lookup.
    if (displayed.lookup?.fileId !== message.fileId) {
      displayed.lookup = {fileId: message.fileId, row: displayed.scene.find_file_id(message.fileId)};
    }
    row = displayed.lookup.row;
  }
  const bytes = displayed.scene.snapshot(message.params);
  const key = String(message.generation)+':' + (typeof message.fileId==='string' ? message.fileId:'');
  if (snapshotCache.avoids(bytes,message,message.view,key)) {
    postMessage({kind:'unchanged',generation:message.generation,view:message.view,frame:displayed.frame,
      reused:snapshotCache.reused,sent:snapshotCache.sent,
      bondDocument:message.bondDocument,bondRevision:message.bondRevision});
    return;
  }
  const reply = {
    kind: 'snapshot', bondDocument:message.bondDocument,bondRevision:message.bondRevision, generation: message.generation, view: message.view, frame: displayed.frame, row, bytes, fileId: message.fileId, reused:snapshotCache.reused, sent:snapshotCache.sent,
  };
  const transfers = [bytes.buffer];
  if (message.bonds === true && typeof BondSnapshot === 'function') {
    const begin = performance.now();
    bondCache ??= new BondSnapshot();
    reply.bondMode = message.bondMode;
    reply.bonds = bondCache.infer_stream(bytes, displayed.scene, displayed.frame, message.bondMode);
    if (message.bondMode === 1) {
      const orders = bondCache.inferred_orders(bytes,displayed.scene,displayed.frame);
      if (orders.length) { reply.bondOrders=orders; transfers.push(orders.buffer); }
    }
    reply.bondMs = performance.now() - begin;
    transfers.push(reply.bonds.buffer);
  }
  postMessage(reply, transfers);
}

async function pump() {
  if (active || stopped) return;
  active = true;
  try {
    while (pending && !stopped) {
      const job = pending;
      pending = undefined;
      const obsolete = () => stopped || job.generation !== newest;
      let entry, owns = false;
      try {
        entry = cache.get(job.frame);
        const cacheHit = !!entry;
        if (!entry) {
          const [start, end, atoms] = index?.frame(job.frame) ?? [];
          if (!atoms) throw new Error('所选帧还没有完成索引。');
          if (atoms > MAX_SEEK_ATOMS || end - start > MAX_SEEK_BYTES)
            throw new Error('轨迹原型的单帧上限为 100 万原子和 32 MiB。');
          const scene = new StreamingXyz(extended);
          entry = {scene, atoms, sourceBytes: end - start};
          owns = true;
          if (sourceBytes && end <= indexedBytes) {
            for (let at = start; at < end && !obsolete(); at += FRAME_CHUNK) {
              scene.feed(sourceBytes.subarray(at, Math.min(end, at + FRAME_CHUNK)));
              // A small single burst does not need an extra timer tick.
              if (at + FRAME_CHUNK < end) await yieldTasks();
            }
            if (obsolete()) continue;
          } else {
            const read = await readStream(source.slice(start, end), FRAME_CHUNK, obsolete, bytes => scene.feed(bytes));
            if (!read || obsolete()) continue;
          }
          scene.finish();
          if (scene.parsed() !== atoms) throw new Error('帧内容与原子数索引不一致。');
          remember(job.frame, entry);
          owns = cache.get(job.frame) !== entry;
        } else {
          cache.delete(job.frame);
          cache.set(job.frame, entry);
        }
        if (obsolete()) continue;
        const last = displayed;
        if (last && last !== entry && cache.get(last.frame) !== last) last.scene.free();
        entry.frame = job.frame;
        entry.generation = job.generation;
        displayed = entry;
        owns = false;
        postMessage({
          kind: 'frame', frame: job.frame, generation: job.generation, atoms: entry.atoms,
          cacheHit, bufferedSource: !!sourceBytes, bounds: entry.scene.bounds(), lattice: entry.scene.lattice(), origin: entry.scene.origin?.(), pbc: entry.scene.pbc(),
          hasIds: entry.scene.has_ids(),
        });
        if (job.params) select(job);
      } catch (error) {
        if (!obsolete()) postMessage({kind: 'seek-error', generation: job.generation, error: String(error)});
      } finally {
        if (owns) entry.scene.free();
      }
    }
  } finally {
    active = false;
  }
}

let opening = false;
self.onmessage = ({data}) => {
  if ((data.kind === 'open' || data.kind === 'sample') && !opening) {
    opening = true;
    (async()=>{
      let file=data.file;
      if(data.kind==='sample'){
        const response=await (await import('./sample-fetch.js')).fetchSample(data.url);
        const length=Number(response.headers.get('content-length'));
        if (!(0 < length && length <= 2147483648)) throw new Error('轨迹样本大小无效。');
        file=await response.blob();
      }
      await open(file,data.extended===true);
    })().catch(fail);
  } else if (data.kind === 'seek' && Number.isSafeInteger(data.generation)
      && data.generation > newest && Number.isInteger(data.frame) && data.frame >= 0) {
    newest = data.generation;
    pending = data;
    pump().catch(fail);
  } else if (data.kind === 'view') {
    try { select(data); }
    catch (error) {
      postMessage({kind: 'seek-error', generation: data.generation, error: String(error)});
    }
  }
};
