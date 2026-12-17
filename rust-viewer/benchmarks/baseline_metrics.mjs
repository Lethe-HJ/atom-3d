import assert from 'node:assert/strict';
import { execFile, execFileSync } from 'node:child_process';
import { promisify } from 'node:util';

const exec = promisify(execFile);
export function chromeTreeRssKiB(table, root) {
  const children = new Map();
  for (const line of table.trim().split('\n')) {
    const [pid, ppid, rss] = line.trim().split(/\s+/).map(Number);
    if ([pid, ppid, rss].every(Number.isFinite)) {
      if (!children.has(ppid)) children.set(ppid, []);
      children.get(ppid).push(pid);
    }
  }
  const all = new Set([root]);
  for (const pid of all) for (const child of children.get(pid) ?? []) all.add(child);
  const rows = table.trim().split('\n').map(l => l.trim().split(/\s+/).map(Number));
  if (!rows.some(([pid]) => pid === root)) return null;
  return rows.filter(([pid,,rss]) => all.has(pid) && Number.isFinite(rss))
    .reduce((sum, [,,rss]) => sum + rss, 0);
}

export function startRssSampler(pid, everyMs = 100) {
  const start = performance.now();
  const samples = [];
  let active = null;
  let stopped = false;
  const tick = () => {
    if (active || stopped) return;
    active = exec('ps', ['-axo','pid=,ppid=,rss=']).then(({stdout}) => {
      const rss = chromeTreeRssKiB(stdout, pid);
      if (rss !== null) samples.push([Number((performance.now()-start).toFixed(2)),rss]);
    }).catch(() => {}).finally(() => { active = null; });
  };
  tick();
  const timer = setInterval(tick, everyMs);
  return async () => {
    clearInterval(timer);
    stopped = true;
    await active;
    return {periodMs:everyMs,samples,approximatePeakKiB:samples.length ? Math.max(...samples.map(([,v])=>v)) : null};
  };
}

export function compareMetric(oldValues, newValues, tolerance = .10) {
  const median = values => {
    assert(values.length >= 5 && values.every(v=>Number.isFinite(v) && v>0));
    const a = [...values].sort((x,y)=>x-y);
    const m = Math.floor(a.length/2);
    return a.length % 2 ? a[m] : (a[m-1]+a[m])/2;
  };
  const oldMedian=median(oldValues), newMedian=median(newValues);
  const oldSpread=(Math.max(...oldValues)-Math.min(...oldValues))/oldMedian;
  const delta=newMedian/oldMedian-1;
  return {oldMedian,newMedian,delta,oldSpread,
    decision:oldSpread>tolerance ? 'repeat: baseline noisy' : delta>tolerance ? 'regression' : 'pass'};
}

export function macEnvironment() {
  const info = (program,args) => execFileSync(program,args,{encoding:'utf8'}).trim();
  return {os:info('sw_vers',['-productVersion']),build:info('sw_vers',['-buildVersion']),
    chip:info('sysctl',['-n','machdep.cpu.brand_string']),memoryBytes:Number(info('sysctl',['-n','hw.memsize']))};
}
