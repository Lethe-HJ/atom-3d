// Offline compatibility probe for a separately acquired, pinned @spglib/moyo-wasm.
// This does not package the solver or modify the viewer's scientific data.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const root = process.argv[2];
assert(root, 'Usage: node benchmarks/check_moyo_candidate.mjs /path/to/unpacked-moyo-package');
const dir = resolve(root);
const version = JSON.parse(await readFile(join(dir, 'package.json'), 'utf8')).version;
assert.equal(version, '0.22.3', 'Run this acceptance probe against the pinned solver version');
const { default: init, analyze_cell } = await import(pathToFileURL(join(dir, 'moyo_wasm.js')));
await init({ module_or_path: await readFile(join(dir, 'moyo_wasm_bg.wasm')) });
const analyze = (basis, positions, numbers, eps) =>
  analyze_cell(JSON.stringify({ lattice: { basis }, positions, numbers }), eps, 'Standard');
const volume = ([a, b, c, d, e, f, g, h, i]) =>
  a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
const near = (a, b) => assert.ok(Math.abs(a - b) < 1e-9, `${a} vs ${b}`);

const skew = [4, 0, 0, 4, 4, 0, 0, 0, 4];
const p = [1 / 7, 2 / 11, 3 / 13];
const positions = [p, [p[0], p[1] + .5, p[2] + .5]];
for (const [classes, number, primitiveVolume, count] of [
  [[26, 26], 229, 32, 1],
  [[55, 17], 221, 64, 2],
  // Equal elements with distinct site chemistries can be represented by
  // distinct positive identity classes rather than losing the distinction.
  [[1, 2], 221, 64, 2],
]) {
  const d = analyze(skew, positions, classes, 1e-5);
  assert.equal(d.number, number);
  assert.equal(d.prim_std_cell.positions.length, count);
  near(volume(d.prim_std_cell.lattice.basis), primitiveVolume);
  near(volume(d.std_cell.lattice.basis), 64);
  assert.deepEqual([...new Set(d.prim_std_cell.numbers)].sort(), [...new Set(classes)].sort());
}

const cubic = [4, 0, 0, 0, 4, 0, 0, 0, 4];
const perturbed = [[0, 0, 0], [.501, .5, .5]];
const original = JSON.stringify(perturbed);
for (const [eps, number, count] of [[1e-5, 129, 2], [1e-4, 129, 2], [1e-3, 129, 2], [1e-2, 229, 1]]) {
  const d = analyze(cubic, perturbed, [26, 26], eps);
  assert.equal(d.number, number);
  assert.equal(d.prim_std_cell.positions.length, count);
  near(d.symprec, eps);
  if (count === 1) {
    // The accepted body-centering translation changes the observed pair
    // vector by 0.004 Å. A change of origin cannot repair that difference.
    const dx = (perturbed[1][0] - perturbed[0][0] - .5) * 4;
    near(dx, .004);
    const [left, right] = d.std_cell.positions;
    right.forEach((x, i) => near(Math.abs(x - left[i]), .5));
  }
}
assert.equal(JSON.stringify(perturbed), original);
console.log('Moyo 0.22.3: skew basis, chemistry identities, primitive volumes, and non-lossless refinement verified.');
