// Offline gate for the frozen M5 full-draw format. Legacy per-window "pass"
// is diagnostic only; never infer stable 60 FPS from a single long window.
import { readFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

export const gate = Object.freeze({
  fps: 58.8,
  p95Ms: 20.83,
  // Explicit engineering budget: at most two nominal 60 Hz frame periods.
  maxDrainMs: 2 * 1000 / 60,
  shortRepeats: 3,
  shortSeconds: 4,
  longSeconds: 12,
});

function verdict(row, atoms) {
  if (!row || row.atoms !== atoms || row.instances !== atoms) return 'wrong instance count';
  if (!['queue', 'readback'].includes(row.completion)) return 'GPU completion unavailable';
  const values = [row.drainedFps, row.p95, row.drainMs];
  if (values.some(n => !Number.isFinite(n) || n < 0)) return 'invalid timing';
  if (row.drainedFps < gate.fps || row.p95 > gate.p95Ms) return 'throughput';
  if (row.drainMs > gate.maxDrainMs) return 'queue tail';
  return 'pass';
}

export function summarizeFullDraw({ short, sustain }) {
  for (const group of [short, sustain]) {
    if (group?.mode !== 'full' || group.native !== true ||
        group.adapter?.fallback !== false || group.adapter?.vendor !== 'apple' ||
        group.device?.[0] !== 1920 || group.device?.[1] !== 1080 ||
        !Array.isArray(group.results)) throw new Error('Expected native Apple Metal full draw at 1920×1080');
  }
  if (short.seconds !== gate.shortSeconds || sustain.seconds < gate.longSeconds ||
      !Number.isFinite(sustain.seconds)) throw new Error('Incorrect measurement windows');
  const counts = [...new Set([...short.results, ...sustain.results].map(r => r.atoms))]
    .filter(n => Number.isSafeInteger(n) && n > 0).sort((a, b) => a - b);
  const candidates = counts.map(atoms => {
    const brief = short.results.filter(r => r.atoms === atoms).map(r => verdict(r, atoms));
    const long = sustain.results.filter(r => r.atoms === atoms).map(r => verdict(r, atoms));
    const stable = brief.length >= gate.shortRepeats && long.length >= 1 &&
      [...brief, ...long].every(x => x === 'pass');
    return { atoms, short: brief, sustain: long, stable };
  });
  return { highestStable: candidates.filter(r => r.stable).at(-1)?.atoms ?? null, candidates };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const input = process.argv[2] ?? new URL('./results/m5-full-draw.json', import.meta.url);
  const result = summarizeFullDraw(JSON.parse(await readFile(input, 'utf8')));
  console.log(JSON.stringify(result, null, 2));
  if (result.highestStable === null) process.exitCode = 1;
}
