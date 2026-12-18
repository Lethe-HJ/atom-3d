// Called by smoke_chrome.mjs with ATOM3D_PERF_RESULT. Uses a fresh headless
// browser and explicit fixture paths. All CPU numbers are Chrome process time.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { macEnvironment, startRssSampler } from './baseline_metrics.mjs';

export async function perfMatrix({ cdp, chrome, url, js, poll, send, choose, state, metrics, native, adapter, unexpected }) {
  const info = await (await fetch('http://127.0.0.1:' + cdp + '/json/version')).json();
  const socket = new WebSocket(info.webSocketDebuggerUrl);
  await once(socket,'open');
  const pending = new Map();
  let sequence = 0;
  socket.addEventListener('message', ({ data }) => {
    const m = JSON.parse(data), f = pending.get(m.id);
    if (!f) return;
    pending.delete(m.id);
    m.error ? f.reject(new Error(m.error.message)) : f.resolve(m.result);
  });
  const system = (method) => {
    const id = ++sequence, f = Promise.withResolvers();
    pending.set(id, f);
    socket.send(JSON.stringify({id,method}));
    return f.promise;
  };
  const cpu = async () => {
    const {processInfo} = await system('SystemInfo.getProcessInfo');
    assert(processInfo.some(p => p.type === 'browser' && p.id === chrome.pid));
    return {ms:performance.now(), list:processInfo};
  };
  const cpuDelta = (a,b) => {
    const old = new Map(a.list.map(p => [p.id,p]));
    const byType = {};
    for (const p of b.list) {
      const prior = old.get(p.id);
      if (prior && prior.type === p.type) old.delete(p.id);
      const now = Math.max(0,p.cpuTime - (prior?.type === p.type ? prior.cpuTime : 0));
      byType[p.type] = (byType[p.type] ?? 0) + now;
    }
    return {corePercent:100000 * Object.values(byType).reduce((sum,v)=>sum+v,0)/(b.ms-a.ms),
      typeCpuSeconds:byType, disappeared:[...old.values()].map(p=>p.type), windowMs:b.ms-a.ms};
  };
  const round = Number(process.env.ATOM3D_PERF_SECONDS || '4');
  assert(2 <= round && round <= 30);
  const c = 'document.querySelector("#scene")';
  const display = native ? [1920,1080] : [1280,720];
  const select = name => 'document.getElementById(' + JSON.stringify(name) + ')';
  const click = name => js(select(name) + '.click()');
  const settle = () => js('new Promise(ok=>requestAnimationFrame(()=>requestAnimationFrame(ok)))');
  const rows = [];
  const files = [];
  async function reset() {
    await send('Page.navigate',{url});
    await poll('document.querySelector("#file") && !document.querySelector("#file").disabled');
    await js(c + '.style.cssText="position:fixed;left:0;top:0;width:'+display[0]+'px;height:'+display[1]+'px"');
    await poll(c+'.width === '+display[0]+' && '+c+'.height === '+display[1]);
    await js(`(() => {
      const original=GPUQueue.prototype.submit;
      window.atom3dMeasure={ times:null };
      GPUQueue.prototype.submit=function(...args) {
        const result=original.apply(this,args);
        window.atom3dMeasure.times?.push(performance.now());
        return result;
      };
      window.atom3dInput=(work, ms) => {
        const c=document.getElementById('scene'), start=performance.now();
        if (work==='idle') return new Promise(done =>
          setTimeout(()=>done({durationMs:performance.now()-start,callbacks:0,changes:0}),ms));
        let callbacks=0,last=0,changes=0;
        return new Promise(done => {
          const step=t=>{
            const elapsed=t-start;
            if (elapsed>=ms) return done({durationMs:elapsed,callbacks,changes});
            callbacks++;
            if (work==='rotate') {
              c.dispatchEvent(new KeyboardEvent('keydown',{key:Math.floor(elapsed/500)%4<2?'ArrowRight':'ArrowLeft',bubbles:true}));
            } else if (work==='density' && elapsed-last>260 && c.dataset.densityState==='ready') {
              const slider=document.getElementById('density-slider');
              slider.value=changes%2===0?0.38:0.2;
              slider.dispatchEvent(new Event('input',{bubbles:true})); last=elapsed; changes++;
            } else if (work==='seek' && elapsed-last>150 && c.dataset.trajectoryState==='ready') {
              const slider=document.getElementById('trajectory-slider');
              slider.value=(changes*31+17)% (Number(slider.max)+1);
              slider.dispatchEvent(new Event('input',{bubbles:true})); last=elapsed; changes++;
            }
            requestAnimationFrame(step);
          };
          requestAnimationFrame(step);
        });
      };
    })()`);
    await settle();
  }
  async function measure(name,mode) {
    if (mode==='rotate') await js('atom3dInput("rotate", 850)');
    await settle();
    const offRss = startRssSampler(chrome.pid,250);
    let a,b, stats, stamps, rss;
    try {
      a=await cpu();
      [stats,stamps] = await js(`(async()=>{
        atom3dMeasure.times=[];
        const data=await atom3dInput(${JSON.stringify(mode)},${round*1000});
        const times=atom3dMeasure.times; atom3dMeasure.times=null;
        return [data,times];
      })()`);
      b=await cpu();
    } finally { rss = await offRss(); }
    assert(rss.approximatePeakKiB > 0);
    const intervals = stamps.slice(1).map((t,i)=>t-stamps[i]).sort((a,b)=>a-b);
    const quantile = p => intervals.length ? intervals[Math.ceil(p*intervals.length)-1] : null;
    const row={name,mode,frames:stamps.length,fps:stamps.length*1000/stats.durationMs,p50:quantile(.5),p95:quantile(.95),
      callbacks:stats.callbacks, changes:stats.changes, durationMs:stats.durationMs,
      peakRssMiB:rss.approximatePeakKiB/1024, rssSamples:rss.samples.length,
      ...cpuDelta(a,b), ...await metrics()};
    if (mode==='rotate') assert(stamps.length > 2, 'rotation produced no measurable GPU submissions');
    rows.push(row);
    console.log(JSON.stringify({perfCase:row}));
  }
  const imported = n => state('importState')+' === "complete" && '+state('importDeclared')+' === "'+n+'" && '+state('importFirstPreviewMs');
  async function openAndSample(name,path,selector,ready) {
    const sampler=startRssSampler(chrome.pid,100), a=await cpu();
    let rss;
    try {
      await choose(resolve(path),selector);
      await poll(ready,180000);
    } finally { rss=await sampler(); }
    files.push({name, file:path.split('/').at(-1), ...await metrics(), peakRssMiB:rss.approximatePeakKiB/1024, ...cpuDelta(a,await cpu())});
    await settle();
  }
  try {
    await reset();
    await measure('LiFePO4 idle','idle');
    await measure('LiFePO4 rotate, HUD off','rotate');
    await click('fps-switch');
    await measure('LiFePO4 rotate, HUD on','rotate');
    await click('fps-switch');
    await reset();
    await click('repeat-71');
    await poll(imported(10021508),90000);
    await measure('virtual 71³, rotate','rotate');
    for (const [name,key,count] of [['synthetic 10M','ATOM3D_PERF_XYZ',10000000],['nanoporous gold 11.22M','ATOM3D_PERF_GOLD',11222395]]) {
      if (!process.env[key]) continue;
      await reset();
      await openAndSample(name,process.env[key],'#file',imported(count));
      await measure(name+', rotate','rotate');
      if (key.endsWith('GOLD')) {
        await js(`(() => {
          const control=document.getElementById('bond-mode');
          control.value='coordination';
          control.dispatchEvent(new Event('change',{bubbles:true}));
        })()`);
        await click('bonds');
        await poll(state('bondCount')+' > 0',30000);
        await measure(name+', rotate + bonds','rotate');
      }
    }
    const density=process.env.ATOM3D_PERF_CHGCAR;
    if (density) {
      await reset();
      await openAndSample('Si CHGCAR', density, '#density-file',state('densityState')+' === "ready" && '+state('densityGrid')+' === "60x60x60"');
      await measure('Si density surface, rotate','rotate');
      await measure('Si density surface, iso changes','density');
    }
    const trajectory=process.env.ATOM3D_PERF_TRAJECTORY;
    if (trajectory) {
      await reset();
      await openAndSample('GST trajectory', trajectory, '#trajectory-file',state('trajectoryState')+' === "ready" && '+state('trajectoryFrame')+' === "0"');
      await click('trajectory-play');
      await measure('GST trajectory playback','idle');
      if (await js(select('trajectory-play')+'.textContent.includes("暂停")')) await click('trajectory-play');
      await measure('GST trajectory repeated seeks','seek');
    }
    assert.equal(unexpected.length,0,unexpected.join('\n'));
    const data={test:'atom-3d-performance-matrix-v1', native, adapter, canvas:display,
      chrome:info.Browser, source:process.env.ATOM3D_SOURCE_SHA || null,
      machine:native ? macEnvironment() : {os:process.platform},
      notes:'FPS and intervals are GPUQueue submissions, not compositor/display or GPU time. CPU is total Chrome-process CPU; 100% = one core. RSS sums OS resident pages (shared pages may count twice). Imports include file open and ready; RSS peak is sampled.',
      rows, files};
    await writeFile(process.env.ATOM3D_PERF_RESULT, JSON.stringify(data,null,2)+'\n');
  } finally { socket.close(); }
}
