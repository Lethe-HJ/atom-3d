import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chromeTreeRssKiB,compareMetric } from './baseline_metrics.mjs';

test('RSS sums only isolated Chrome descendants, including unordered grandchildren',()=>{
  assert.equal(chromeTreeRssKiB('14 13  100\n40 1 9000\n10 1 50\n13 10 350\n',10),500);
  assert.equal(chromeTreeRssKiB('14 13 100\n',10),null);
});
test('comparison rejects non-finite/non-repeatable input and classifies regressions',()=>{
  const a=[99,100,101,102,100];
  assert.equal(compareMetric(a,[105,106,107,108,109]).decision,'pass');
  assert.equal(compareMetric(a,[109,111,112,113,114]).decision,'regression');
  assert.equal(compareMetric([80,90,100,110,120],a).decision,'repeat: baseline noisy');
  assert.throws(()=>compareMetric(a,[100]));
  assert.throws(()=>compareMetric(a,[100,100,100,Infinity,100]));
});
