// Node 22+ regression harness for the actual module Worker and release WASM.
// This is not a browser or GPU benchmark. Use a real XYZ file as argv[2].
import { openAsBlob } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { performance } from 'node:perf_hooks';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';

const input = process.argv[2];
assert(input, 'Usage: node benchmarks/smoke_worker.mjs path/to/input.xyz [expected-count]');
const file = await openAsBlob(input);
const base = new URL('../dist/', import.meta.url);
const bindings = await import(new URL('pkg/structure.js', base));
bindings.initSync({ module: await readFile(fileURLToPath(new URL('pkg/structure_bg.wasm', base))) });

const start = performance.now();
let frame;
let firstPreviewMs;
let completeMs;
let totalRows;
let largestBytes = 0;
let snapshotCount = 0;
const done = Promise.withResolvers();
globalThis.self = {
  postMessage(payload, transfer = []) {
    const msg = structuredClone(payload, { transfer });
    if (msg.kind === 'error') throw new Error(msg.error);
    if (msg.kind === 'snapshot') {
      assert.equal(msg.bytes.byteLength % 29, 0);
      assert(msg.bytes.byteLength <= 24_576 * 29, 'preview transfer over byte budget');
      largestBytes = Math.max(largestBytes, msg.bytes.byteLength);
      if (msg.bytes.byteLength) firstPreviewMs ??= performance.now() - start;
      snapshotCount++;
      const data = new DataView(msg.bytes.buffer, msg.bytes.byteOffset, msg.bytes.byteLength);
      const ids = new Set();
      for (let offset = 0; offset < msg.bytes.byteLength; offset += 29) {
        const id = data.getUint32(offset, true);
        assert(id < totalRows && !ids.has(id), 'invalid or duplicate source ID');
        ids.add(id);
        assert(Number.isFinite(data.getFloat64(offset + 4, true)));
      }
    } else if (msg.kind === 'progress') {
      if (msg.declared) totalRows = msg.declared;
      if (msg.parsed > 0) {
        if (!frame) {
          const lo = msg.bounds.slice(0, 3);
          const hi = msg.bounds.slice(3);
          const center = Array.from(lo, (v, i) => (v + hi[i]) / 2);
          const radius = Math.max(0.5, Math.hypot(...Array.from(lo, (v, i) => hi[i] - v)) / 2);
          frame = new Float64Array([...center, 0.9 / radius, 0, 0, 0, 1, 1.9, 1.2]);
        }
        self.onmessage({ data: { kind: 'view', seq: snapshotCount, params: frame } });
      }
      if (msg.done) {
        completeMs = performance.now() - start;
        assert.equal(msg.declared, msg.parsed);
        if (process.argv[3]) assert.equal(msg.parsed, Number(process.argv[3]));
        done.resolve();
      }
    }
  },
  close() { done.reject(new Error('Worker closed unexpectedly')); }
};
await import(new URL('xyz-worker.js', base));
self.onmessage({ data: { kind: 'open', file } });
await done.promise;
assert(firstPreviewMs != null, 'never saw a non-empty preview');
console.log(JSON.stringify({ rows: totalRows, firstPreviewMs, completeMs, snapshotCount,
  largestSnapshotBytes: largestBytes, runtime: 'Node module Worker harness + WASM; no browser/GPU' }, null, 2));
