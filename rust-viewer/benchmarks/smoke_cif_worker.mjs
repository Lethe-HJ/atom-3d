// Builds exercise the shipped structure Worker and WASM; no browser UI or GPU.
import assert from 'node:assert/strict';
import {Worker} from 'node:worker_threads';
import {readFile} from 'node:fs/promises';
import {pathToFileURL} from 'node:url';
import {resolve} from 'node:path';

const [dist, snIn] = process.argv.slice(2);
assert(dist, 'Usage: node benchmarks/smoke_cif_worker.mjs DIST [4003024.cif]');
const url = pathToFileURL(resolve(dist, 'xyz-worker.js')).href;
const adapter = `
import {parentPort, workerData} from 'node:worker_threads';
import {readFile} from 'node:fs/promises';
const realFetch = globalThis.fetch;
globalThis.fetch = async (input, options) => String(input).startsWith('file:')
  ? new Response(await readFile(new URL(input)), {headers:{'Content-Type':'application/wasm'}})
  : realFetch(input, options);
globalThis.self = {postMessage: (message, transfer) => parentPort.postMessage(message, transfer),
  close: () => parentPort.close()};
await import(workerData);
parentPort.on('message', data => self.onmessage({data}));
`;

const workers = [];
const makeWorker = () => {
  const worker = new Worker(new URL('data:text/javascript,' + encodeURIComponent(adapter)), {workerData:url});
  workers.push(worker);
  return data => new Promise((resolve, reject) => {
    const done = () => {clearTimeout(timeout); worker.off('message', onMessage); worker.off('error', onError);};
    const onMessage = m => {done(); resolve(m);};
    const onError = e => {done(); reject(e);};
    const timeout = setTimeout(() => {done(); reject(new Error('Worker timeout for ' + data.kind));}, 15000);
    worker.once('message', onMessage);
    worker.once('error', onError);
    worker.postMessage(data);
  });
};

const fixture = `data_fourfold
_cell_length_a 4
_cell_length_b 4
_cell_length_c 6
_cell_angle_alpha 90
_cell_angle_beta 90
_cell_angle_gamma 90
_space_group_it_number 75
loop_
_space_group_symop_operation_xyz
'x,y,z'
'-y,x,z'
'-x,-y,z'
'y,-x,z'
loop_
_atom_site_label
_atom_site_type_symbol
_atom_site_fract_x
_atom_site_fract_y
_atom_site_fract_z
_atom_site_occupancy
Si1 Si .25 0 .25 .8
`;
const upload = file => ({kind:'cif', file:new Blob([file])});
const ready = async (send, data) => {
  assert.deepEqual(await send({kind:'cif-probe'}), {cifProtocol:1,cifEditProtocol:1});
  const m = await send(upload(data));
  assert.equal(m.kind,'progress');
  assert.equal(m.cifRevision,0);
  return m;
};
const view = (seq,cifRevision,scale=.25) => ({
  kind:'view',seq,cifRevision,params:Float64Array.of(0,0,0,scale,0,0,0,1,2,2),
});
const points = m => {
  assert.equal(m.kind,'snapshot');
  const bytes = new DataView(m.bytes.buffer,m.bytes.byteOffset,m.bytes.byteLength);
  assert.equal(bytes.byteLength % 29,0);
  const out = new Map();
  for(let i=0;i<bytes.byteLength;i+=29) {
    const row=bytes.getUint32(i,true);
    assert(!out.has(row));
    out.set(row, [4,12,20].map(o=>bytes.getFloat64(i+o,true)));
  }
  return out;
};
const closePoint = (actual, expected) => {
  assert(actual);
  assert(actual.every((v,i) => Math.abs(v-expected[i])<1e-9), JSON.stringify({actual,expected}));
};

try {
  const send=makeWorker();
  const imported=await ready(send,fixture);
  assert.equal(imported.declared,4);
  assert(imported.cifSummary.includes('应用 4 条'));
  const original=points(await send(view(1,0)));
  const edited=await send({kind:'cif-change',command:'apply',values:[8,4,6,90,90,90],keepCartesian:true,cifRevision:0,requestId:1,row:2});
  assert.equal(edited.kind,'cif-result');
  assert.equal(edited.cifRevision,1);
  assert.equal(edited.selectedRow,2);
  assert.match(edited.cifSummary,/派生 P 1.*仅作来源/);
  assert.equal(edited.baseCell[0],8);
  const after=points(await send(view(2,1)));
  assert.equal(after.size,4);
  for (const [id,p] of original) closePoint(after.get(id),p);
  assert.equal((await send(view(3,0))).kind,'cif-stale-view');
  assert.equal((await send({kind:'cif-change',command:'undo',requestId:2,cifRevision:0})).kind,'cif-error');
  const undo=await send({kind:'cif-change',command:'undo',requestId:3,cifRevision:1});
  assert.equal(undo.cifRevision,2);
  assert.equal(undo.baseCell[0],4);
  assert.match(undo.cifSummary,/应用 4 条/);
  const repeat=await send({kind:'cif-change',command:'repeats',values:[2,2,1],requestId:4,cifRevision:2});
  assert.equal(repeat.declared,16);
  const virtual=points(await send(view(4,3)));
  assert.equal(virtual.size,16);
  closePoint(virtual.get(8),[1,4,1.5]);
  const plan=await send({kind:'cif-export-prepare',requestId:5,cifRevision:3});
  assert.equal(plan.kind,'cif-export-ready');
  assert.equal(plan.rows,16);
  const resize=await send({kind:'cif-change',command:'repeats',values:[3,2,1],requestId:6,cifRevision:3,row:8});
  assert.equal(resize.selectedRow,12);
  const site=await send({kind:'cif-site',cifRevision:4,row:12});
  assert.match(site.text,/偏移 \(0, 1, 0\)/);
  closePoint(points(await send(view(5,4))).get(12),[1,4,1.5]);
  assert.equal((await send({kind:'cif-export-next',requestId:7,cifRevision:4,planId:plan.planId,from:0})).kind,'cif-error');
  const output=await send({kind:'cif-export-prepare',requestId:8,cifRevision:4});
  const chunk=await send({kind:'cif-export-next',requestId:9,cifRevision:4,planId:output.planId,from:0});
  assert.equal(chunk.kind,'cif-export-chunk');
  assert.equal(chunk.done,true);
  assert.equal(chunk.bytes.length,output.bytes);
  const reopened=await ready(makeWorker(),chunk.bytes);
  assert.equal(reopened.declared,24);
  assert.match(reopened.cifSummary,/文件声明 P 1/);

  const drop=await send({kind:'cif-change',command:'repeats',values:[3,1,1],requestId:10,cifRevision:4,row:12});
  assert.equal(drop.selectedRow,-1);
  const giant=await send({kind:'cif-change',command:'repeats',values:[100,100,250],requestId:11,cifRevision:5});
  assert.equal(giant.declared,10_000_000);
  const limited=points(await send(view(6,6,.001)));
  assert.equal(limited.size,24_576);
  assert.equal((await send({kind:'cif-export-prepare',requestId:12,cifRevision:6})).kind,'cif-error');

  if (snIn) {
    const real=makeWorker();
    assert.equal((await ready(real,await readFile(snIn))).declared,6);
    const refused=await real({kind:'cif-export-prepare',requestId:1,cifRevision:0});
    assert.equal(refused.kind,'cif-error');
    assert.match(refused.error,/disorder/);
    assert.equal(points(await real(view(1,0))).size,6);
  }
  console.log('CIF Worker: revisioned cell edits, identity-preserving virtual grids, bounded 10M preview, stale export rejection, P1 reopen' + (snIn ? ', and real Sn/In refusal' : '') + ' passed.');
} finally {
  await Promise.all(workers.map(worker=>worker.terminate()));
}
