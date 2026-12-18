import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { summarizeFullDraw } from './full_draw_gate.mjs';

const input = JSON.parse(readFileSync(new URL('./results/m5-full-draw.json', import.meta.url), 'utf8'));
const target = 1310720;
function pick(summary, atoms) { return summary.candidates.find(r => r.atoms === atoms); }

test('frozen data retains the repeated 1.31M result and rejects the 1.44M edge', () => {
  assert.equal(input.sustain.validatedGood, true, 'legacy diagnostic flag');
  const summary = summarizeFullDraw(input);
  assert.equal(summary.highestStable, target);
  assert.equal(pick(summary, target).stable, true);
  const edge = pick(summary, 1441792);
  assert.equal(edge.stable, false);
  assert.deepEqual(edge.sustain, ['queue tail']);
});

test('submission FPS alone cannot qualify when GPU completion is missing', () => {
  const copy = structuredClone(input);
  const row = copy.sustain.results.find(r => r.atoms === target);
  row.completion = 'unavailable: AbortError';
  row.fps = 60;
  row.drainedFps = null;
  assert.deepEqual(pick(summarizeFullDraw(copy), target).sustain, ['GPU completion unavailable']);
});

test('separate queue tail and repeat requirements cannot be diluted by longer windows', () => {
  const copy = structuredClone(input);
  copy.sustain.seconds = 50;
  copy.sustain.results.find(r => r.atoms === target).drainMs = 70;
  assert.equal(pick(summarizeFullDraw(copy), target).stable, false);
  const onlyOne = structuredClone(input);
  onlyOne.short.results = [onlyOne.short.results.find(r => r.atoms === target)];
  assert.equal(pick(summarizeFullDraw(onlyOne), target).stable, false);
});

test('invalid timings or partial instance count cannot pass', () => {
  const copy = structuredClone(input);
  let row = copy.sustain.results.find(r => r.atoms === target);
  row.drainMs = -1;
  assert.deepEqual(pick(summarizeFullDraw(copy), target).sustain, ['invalid timing']);
  row.instances--;
  assert.deepEqual(pick(summarizeFullDraw(copy), target).sustain, ['wrong instance count']);
});
