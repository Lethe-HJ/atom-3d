// Build-time only: improve the wire encoding without changing the WASM or
// compiling the viewer for a slower runtime profile.
import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { gunzipSync } from 'node:zlib';
import zopfli from '@gfx/zopfli';

const file = process.argv[2];
assert(file, 'Supply the viewer entry WASM.');
const source = await readFile(file);
const baseline = await readFile(file + '.gz');
const candidate = await new Promise((resolve,reject) => {
  zopfli.gzip(source, {numiterations:15}, (error, output) =>
    error ? reject(error) : resolve(Buffer.from(output)));
});
assert.deepEqual(gunzipSync(candidate), source, 'viewer gzip must decode byte-for-byte');
if (candidate.length < baseline.length) await writeFile(file + '.gz', candidate);
console.log('Viewer WASM gzip: '+baseline.length+' → '+Math.min(baseline.length,candidate.length)+' bytes (identical decoded module)');
