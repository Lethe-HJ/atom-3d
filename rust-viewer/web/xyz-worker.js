import {SnapshotCache} from './snapshot-cache.js';
import init, * as capabilities from './pkg/structure.js';
const { BondSnapshot, CifPreview, ExplicitMolecule, PeriodicCrystal, StreamingXyz } = capabilities;

const FIRST_BYTES = 64 * 1024;
const INITIAL_BYTES = 512 * 1024;
const MIN_BYTES = FIRST_BYTES;
const MAX_BYTES = 4 * 1024 * 1024;
const REPORT_INTERVAL_MS = 200;
const PARSE_TARGET_MS = 14;
const PARSE_SLOW_MS = 25;
const yieldToMessages = () => new Promise(resolve => setTimeout(resolve, 0));

let scene;
let bondCache;
let streamingSource = false;
let explicit = false;
let cif = false;
let cifReady = false;
let cifRevision = 0;
let cifPlan;
let nextCifPlan = 0;
let retainedSource;
let streamReader;
let started = false;
let failed = false;
const snapshotCache = new SnapshotCache();
let editRevision = 0;
let exportBusy = false;
const sourceSize = () => retainedSource?.size ?? 0;
const timings = { ioMs: 0, parseMs: 0, sampleMs: 0, readCalls: 0 };

function releaseReadStream() {
  const reader = streamReader;
  streamReader = undefined;
  if (!reader) return;
  // We stop at File.size rather than needing another read past the final byte.
  // Cancellation closes the source, including when a view fails mid-read.
  reader.cancel().catch(() => {});
  reader.releaseLock();
}

function fail(error) {
  if (failed) return;
  failed = true;
  releaseReadStream();
  scene?.free();
  scene = undefined;
  retainedSource = undefined;
  bondCache?.free();
  bondCache = undefined;
  self.postMessage({ kind: 'error', error: String(error) });
  self.close();
}

async function ingest(file, extended) {
  await init();
  scene = new StreamingXyz(extended);
  streamingSource = true;
  if (extended && typeof file.slice === 'function') retainedSource = file;
  let read = 0;
  let chunkBytes = INITIAL_BYTES;
  let lastReport = -Infinity;
  let reportedAtoms = false;
  let metadataSent = false;
  const progress = (done, parsed) => {
    let metadata;
    if (extended && parsed > 0 && !metadataSent) {
      metadata = { lattice: scene.lattice(), origin: scene.origin?.(), pbc: scene.pbc(), hasIds: scene.has_ids() };
      metadataSent = true;
    }
    self.postMessage({
      kind: 'progress', read, size: file.size, done, metadata,
      parsed, declared: scene.declared(), bounds: scene.bounds(), editMode: done ? scene.edit_mode(sourceSize()) : 0, ...timings,
    });
  };
  const parse = bytes => {
    const firstRead = read === 0;
    const start = performance.now();
    scene.feed(bytes);
    read += bytes.byteLength;
    const now = performance.now();
    const parseElapsed = now - start;
    timings.parseMs += parseElapsed;

    if (!firstRead) {
      // Only synchronous parsing blocks view messages. A slow read does not
      // justify smaller reads: the streaming source can have fixed I/O overhead.
      if (parseElapsed > PARSE_SLOW_MS) {
        chunkBytes = Math.max(MIN_BYTES, chunkBytes / 2);
      } else if (parseElapsed < PARSE_TARGET_MS) {
        chunkBytes = Math.min(MAX_BYTES, chunkBytes * 2);
      }
    }

    const firstAtoms = !reportedAtoms ? scene.parsed() : 0;
    if (firstAtoms > 0 || now - lastReport >= REPORT_INTERVAL_MS) {
      reportedAtoms ||= firstAtoms > 0;
      lastReport = now;
      progress(false, firstAtoms || scene.parsed());
      return true;
    }
    return false;
  };

  const stream = file.stream();
  let byob = true;
  try {
    streamReader = stream.getReader({ mode: 'byob' });
  } catch (error) {
    if (!(error instanceof TypeError)) throw error;
    byob = false;
    streamReader = stream.getReader();
  }

  let buffer = byob ? new ArrayBuffer(FIRST_BYTES) : undefined;
  try {
    while (read < file.size && !failed) {
      const requested = Math.min(file.size - read, read === 0 ? FIRST_BYTES : chunkBytes);
      if (byob && buffer.byteLength < requested) buffer = new ArrayBuffer(requested);
      const ioStart = performance.now();
      const samplesBeforeRead = timings.sampleMs;
      const { value, done } = await (byob
        ? streamReader.read(new Uint8Array(buffer, 0, requested))
        : streamReader.read());
      if (failed) return;
      // Snapshot work can run while the stream read is outstanding.
      timings.ioMs += Math.max(0, performance.now() - ioStart - (timings.sampleMs - samplesBeforeRead));
      timings.readCalls += 1;
      if (done || !value?.byteLength || value.byteLength > file.size - read) {
        throw new Error('本地文件字节流与文件大小不一致。');
      }

      if (byob) {
        // read() transfers the backing buffer; the returned view owns it now.
        buffer = value.buffer;
        // A buffered stream can loop through resolved promises without giving
        // incoming viewport requests their own task. Yield after progress.
        if (parse(value)) await yieldToMessages();
      } else {
        // A default reader can deliver more than requested. Bound parser bursts
        // and still emit the first preview after at most FIRST_BYTES bytes.
        for (let offset = 0; offset < value.byteLength && !failed;) {
          const end = Math.min(value.byteLength, offset + (read === 0 ? FIRST_BYTES : chunkBytes));
          const reported = parse(value.subarray(offset, end));
          offset = end;
          if (reported || offset < value.byteLength) await yieldToMessages();
        }
      }
    }
    if (!failed) {
      const start = performance.now();
      scene.finish();
      timings.parseMs += performance.now() - start;
      progress(true, scene.parsed());
    }
  } finally {
    releaseReadStream();
  }

}

const isCifRevision = data => (data.cifRevision ?? 0) === cifRevision;
const cifShape = () => ({
  bounds: scene.bounds(), declared: scene.declared(),
  metadata: {lattice: scene.lattice(), pbc: Uint8Array.of(1,1,1), hasIds: false},
  cifSummary: scene.summary(),
  cifContacts: typeof scene.contact_eligible === 'function' && scene.contact_eligible(),
  baseCell: scene.base_parameters(), repeats: scene.repeats(), history: scene.history_flags(),
  cifRevision,
});

function cifCommand(data) {
  const requestId = data.requestId;
  try {
    if (!cifReady || data.cifRevision !== cifRevision) {
      throw new Error('晶胞修订已变化，请按当前结构重试。');
    }
    if (data.kind === 'cif-change') {
      if (cifRevision >= Number.MAX_SAFE_INTEGER) throw new Error('晶胞修订超出范围。');
      const oldSelection = Number.isInteger(data.row) && data.row >= 0 &&
        data.row <= 0xffffffff ? scene.selection_key(data.row) : new Uint32Array();
      let changed;
      if (data.command === 'repeats') {
        const a = data.values;
        if (!Array.isArray(a) || a.length !== 3 || a.some(n => !Number.isInteger(n) || n < 1 || n > 0xffffffff)) {
          throw new Error('请输入三个有效的正整数。');
        }
        changed = scene.set_repeats(Uint32Array.from(a));
      } else {
        const values = data.command === 'apply' ? data.values : [];
        if (!Array.isArray(values) || (data.command === 'apply' && (values.length !== 6 || !values.every(Number.isFinite)))) {
          throw new Error('请输入三个有效边长及三个有效角度。');
        }
        changed = scene.change_cell(data.command, Float64Array.from(values), data.keepCartesian === true);
      }
      if (changed) {
        cifRevision++;
        cifPlan = undefined;
      }
      self.postMessage({
        kind: 'cif-result', requestId, changed, selectedRow: scene.row_for_key(oldSelection),
        ...cifShape(),
      });
    } else if (data.kind === 'cif-export-prepare') {
      cifPlan = undefined;
      const [rows, bytes, stride] = scene.prepare_export();
      const id = ++nextCifPlan;
      cifPlan = {id, rows, stride, next: 0};
      self.postMessage({kind: 'cif-export-ready', requestId, cifRevision, planId: id, rows, bytes, stride});
    } else if (data.kind === 'cif-export-next') {
      const plan = cifPlan;
      if (!plan || data.planId !== plan.id || data.from !== plan.next) {
        throw new Error('导出计划已失效，请重新准备。');
      }
      const bytes = scene.export_chunk(plan.next);
      const from = plan.next;
      plan.next += plan.stride;
      const done = plan.next >= plan.rows;
      if (done) cifPlan = undefined;
      self.postMessage({kind:'cif-export-chunk', requestId, cifRevision, planId:plan.id, from, done, bytes}, [bytes.buffer]);
    } else if (data.kind === 'cif-export-cancel') {
      if (cifPlan?.id === data.planId) cifPlan = undefined;
    }
  } catch (error) {
    self.postMessage({kind:'cif-error', requestId, cifRevision, error:String(error)});
  }
}

self.onmessage = ({ data }) => {
  if (failed) return;
  if (data.kind === 'cif-slab-prepare') {
    const {requestId, request} = data;
    if (!Number.isSafeInteger(requestId) || requestId <= 0) return;
    try {
      if (!cif || !cifReady || data.cifRevision !== cifRevision) {
        throw new Error('晶胞修订已变化，请按当前结构重试。');
      }
      if (typeof scene.slab_copy !== 'function') {
        throw new Error('晶体切面模块版本不匹配，请刷新页面。');
      }
      if (typeof request !== 'string' || !request.length || request.length > 1024) {
        throw new Error('切面参数无效。');
      }
      const [json, bytes] = scene.slab_copy(request);
      const report = JSON.parse(json);
      if (!(bytes instanceof Uint8Array) || bytes.byteLength !== report.bytes) {
        throw new Error('切面输出字节长度无效。');
      }
      const blob = new Blob([bytes], {type:'chemical/x-xyz'});
      self.postMessage({kind:'cif-slab-ready', requestId, cifRevision, report, blob});
    } catch (error) {
      self.postMessage({kind:'cif-slab-error', requestId, cifRevision, error:String(error)});
    }
    return;
  }
  if (data.kind === 'cif-standard-prepare') {
    const {requestId, copy} = data;
    if (!Number.isSafeInteger(requestId) || requestId <= 0) return;
    try {
      if (!cif || !cifReady || data.cifRevision !== cifRevision) {
        throw new Error('晶胞修订已变化，请按当前结构重试。');
      }
      if (typeof scene.symmetry_standard_copy !== 'function') {
        throw new Error('晶胞分析模块版本不匹配，请刷新页面。');
      }
      if (typeof copy !== 'string' || !copy.length || copy.length > 2 * 1024 * 1024) {
        throw new Error('标准晶胞结果大小无效。');
      }
      const {cif: cifText, ...report} = JSON.parse(scene.symmetry_standard_copy(copy));
      const blob = new Blob([cifText], {type:'chemical/x-cif'});
      self.postMessage({kind:'cif-standard-ready', requestId, cifRevision, report, blob});
    } catch (error) {
      self.postMessage({kind:'cif-standard-error', requestId, cifRevision, error:String(error)});
    }
    return;
  }
  if (data.kind === 'cif-symmetry-input') {
    const {requestId} = data;
    if (!Number.isSafeInteger(requestId) || requestId <= 0) return;
    try {
      if (!cif || !cifReady || data.cifRevision !== cifRevision) {
        throw new Error('晶胞修订已变化，请按当前结构重试。');
      }
      if (typeof scene.symmetry_input !== 'function') {
        throw new Error('晶胞分析模块版本不匹配，请刷新页面。');
      }
      self.postMessage({kind:'cif-symmetry-input-ready', requestId, cifRevision, cell:scene.symmetry_input()});
    } catch (error) {
      self.postMessage({kind:'cif-symmetry-input-error', requestId, cifRevision, error:String(error)});
    }
    return;
  }
  if (cif && ['cif-change','cif-export-prepare','cif-export-next','cif-export-cancel'].includes(data.kind)) {
    cifCommand(data);
    return;
  }
  if (data.kind === 'view') {
    if (!scene || (cif && !cifReady)) return;
    if (cif && !isCifRevision(data)) {
      self.postMessage({kind:'cif-stale-view',seq:data.seq,cifRevision});
      return;
    }
    try {
      const start = performance.now();
      const bytes = scene.snapshot(data.params);
      timings.sampleMs += performance.now() - start;
      if (snapshotCache.avoids(bytes,data,data.seq,cif ? cifRevision : editRevision)) {
        self.postMessage({kind:'unchanged',seq:data.seq,...(cif ? {cifRevision} : {}),bondDocument:data.bondDocument,bondRevision:data.bondRevision,reused:snapshotCache.reused,sent:snapshotCache.sent});
        return;
      }
      const message = { kind: 'snapshot', seq: data.seq, ...(cif ? {cifRevision} : {}), bondDocument:data.bondDocument,bondRevision:data.bondRevision, bytes, sampleMs: timings.sampleMs, reused:snapshotCache.reused, sent:snapshotCache.sent };
      const transfers = [bytes.buffer];
      if (editRevision !== 0) {
        const ids = scene.stable_editor_ids(bytes);
        if (ids.length) {
          message.stableIds = ids;
          transfers.push(ids.buffer);
        }
      }
      if (data.bonds === true && explicit) {
        const records=scene.explicit_orders(bytes);
        const pairs=new Uint32Array(2+records.length/3*2);
        const orders=new Uint32Array(records.length/3);
        for(let i=0;i<orders.length;i++) {
          pairs[2+i*2]=records[i*3];
          pairs[3+i*2]=records[i*3+1];
          orders[i]=records[i*3+2];
        }
        Object.assign(message,{bonds:pairs,bondOrders:orders,bondExplicit:true});
        transfers.push(pairs.buffer, orders.buffer);
      } else if (data.bonds === true && cif && data.cifContacts === true) {
        const begin = performance.now();
        message.bondCifContacts = true;
        try {
          message.bonds = scene.snapshot_contacts(bytes);
          transfers.push(message.bonds.buffer);
        } catch (error) {
          message.bondError = String(error);
        }
        message.bondMs = performance.now() - begin;
      } else if (data.bonds === true && !cif && typeof BondSnapshot === 'function') {
        const begin = performance.now();
        bondCache ??= new BondSnapshot();
        message.bondMode = data.bondMode;
        message.bonds = streamingSource ? bondCache.infer_stream(bytes, scene, 0, data.bondMode)
          : bondCache.infer_crystal(bytes, scene, data.bondMode);
        if (data.bondMode === 1 && streamingSource) {
          const orders = bondCache.inferred_orders(bytes,scene,0);
          if (orders.length) { message.bondOrders=orders; transfers.push(orders.buffer); }
        }
        message.bondMs = performance.now() - begin;
        transfers.push(message.bonds.buffer);
      }
      self.postMessage(message, transfers);
    } catch (error) {
      fail(error);
    }
    return;
  }
  if (data.kind === 'edit' || data.kind === 'export-xyz') {
    const reportError = error => self.postMessage({kind:'edit-error', error:String(error)});
    try {
      if (!streamingSource || !scene || exportBusy) throw new Error('当前结构不可编辑，或导出尚未完成。');
      const mode = scene.edit_mode(sourceSize());
      if (mode < 1 || mode > 3) throw new Error('当前结构不可编辑。');
      if (data.kind === 'export-xyz') {
        exportBusy = true;
        (async () => {
          const parts = [];
          if (mode === 1) {
            const stride = scene.xyz_export_rows_per_chunk();
            for (let from = 0; from < scene.parsed(); from += stride) parts.push(scene.xyz_export_chunk(from));
          } else {
            const stride = scene.ext_export_rows_per_chunk();
            const size = sourceSize();
            for (let from = 0; from < scene.parsed(); from += stride) {
              const [lo, hi] = scene.ext_export_range(from, size);
              const bytes = new Uint8Array(await retainedSource.slice(lo, hi).arrayBuffer());
              parts.push(scene.ext_export_chunk(from, size, bytes));
            }
          }
          self.postMessage({kind:'xyz-export', blob:new Blob(parts, {type:'chemical/x-xyz'})});
        })().catch(reportError).finally(() => { exportBusy = false; });
      } else {
        const [changed, undo, redo] = scene.edit(data.command, data.row, data.filter, data.replace, data.values, sourceSize());
        if (changed) {
          editRevision++;
          // The same frame number no longer implies the same molecular graph.
          bondCache?.free();
          bondCache = undefined;
        }
        self.postMessage({kind:'edit-result', changed, undo:!!undo, redo:!!redo, bounds:scene.bounds(), count:scene.parsed()});
      }
    } catch (error) {
      reportError(error);
    }
    return;
  }
  if (data.kind === 'cif-site' && cifReady && isCifRevision(data) && Number.isInteger(data.row) && data.row >= 0 && data.row <= 0xffffffff) {
    const text = scene.site_info(data.row);
    if (typeof text === 'string') self.postMessage({kind:'cif-site', row:data.row, cifRevision, text});
    return;
  }
  if (data.kind === 'source-row' && retainedSource && scene && Number.isInteger(data.row)
      && data.row >= 0 && data.row < scene.parsed()) {
    const [lo, hi] = scene.row_range(data.row);
    retainedSource.slice(lo, hi).text().then(
      text => self.postMessage({kind: 'source-row', row: data.row, text}),
      fail,
    );
    return;
  }
  if (started) return;
  if (data.kind === 'cif-probe') {
    // Do not emit unsolicited messages to older open tabs.
    if (typeof CifPreview === 'function') self.postMessage({ cifProtocol: 1, cifEditProtocol: typeof CifPreview.prototype.change_cell === 'function' ? 1 : 0 });
    return;
  }
  if (data.kind === 'open' || data.kind === 'molfile' || data.kind === 'cif' || data.kind === 'sample') {
    started = true;
    (async()=>{
      let file=data.file;
      if(data.kind==='sample') {
        const response=await (await import('./sample-fetch.js')).fetchSample(data.url);
        const length=Number(response.headers.get('content-length'));
        if(data.format==='molfile' || data.format==='crystal') {
          if (!(0 < length && length <= 8*1024*1024)) throw new Error('MOL/SDF 样本大小无效。');
          file=await response.blob();
        } else {
          if (!(0 < length && length <= 2147483648)) throw new Error('XYZ 样本大小无效。');
          file={size:length,stream:()=>response.body};
        }
      }
      if(data.format==='crystal'){
        await init();
        scene=PeriodicCrystal.from_json(await file.text(),1,1,1);
        const count=scene.source_count();
        self.postMessage({kind:'progress',parsed:count,declared:count,done:true,bounds:scene.bounds(),
          metadata:{lattice:scene.lattice(),pbc:new Uint8Array(),hasIds:false}});
      } else if(data.kind==='cif'){
        if (!(0 < file.size && file.size <= 32*1024*1024)) throw new Error('CIF 预览支持非空且不超过 32 MiB 的文件。');
        await init();
        scene = new CifPreview();
        cif = true;
        const stride = 256 * 1024;
        for (let from = 0; from < file.size; from += stride) {
          const end = Math.min(file.size, from + stride);
          const bytes = new Uint8Array(await file.slice(from, end).arrayBuffer());
          if (bytes.byteLength !== end - from) throw new Error('CIF 文件字节数不一致。');
          scene.feed(bytes);
        }
        scene.finish();
        cifReady = true;
        const shape = cifShape();
        if (data.cifEditProtocol !== 1) shape.cifSummary = shape.cifSummary.replace(/^CIF ·/, "CIF 只读 ·");
        self.postMessage({kind:'progress', parsed:shape.declared, done:true, ...shape});
      } else if(data.kind==='molfile' || data.format==='molfile'){
        if (!(0 < file.size && file.size <= 8*1024*1024)) throw new Error('支持至多 8 MiB 的单记录 V2000 MOL/SDF。');
        await init();
        scene=new ExplicitMolecule(await file.text());
        explicit=true;
        const declared=scene.declared();
        self.postMessage({kind:'progress',parsed:declared,declared,done:true,bounds:scene.bounds(),explicitTopology:true});
      } else {
        await ingest(file,data.extended===true);
      }
    })().catch(fail);
  } else if (data.kind === 'periodic' || data.kind === 'crystal') {
    started = true;
    (async () => {
      await init();
      scene = Array.isArray(data.repeats)
        ? PeriodicCrystal.from_fixture(...data.repeats)
        : new PeriodicCrystal(data.kind === 'crystal' ? 1 : data.repeat);
      self.postMessage({
        kind: 'progress', done: true, parsed: scene.source_count(),
        declared: scene.declared(), bounds: scene.bounds(),
        // Older open tabs reject periodic metadata. Only send it when requested.
        metadata: data.kind === 'crystal' || data.latticeInfo === true
          ? {lattice: scene.lattice(), pbc: Uint8Array.of(1, 1, 1), hasIds: false}
          : undefined,
      });
    })().catch(fail);
  }
};
