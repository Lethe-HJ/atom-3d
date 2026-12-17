#!/usr/bin/env python3
"""Derive a QA-only input-to-WebGPU-submit probe from the pinned R6 Chrome script.

Usage: python3 prepare_r6_submit_probe.py SMOKE_CHROME_MJS OUTPUT_MJS
Place baseline_metrics.mjs next to OUTPUT_MJS and set ATOM3D_SUBMIT_PROBE=1.
The app bundle and primary benchmark are not modified.
"""
import hashlib
import pathlib
import sys

base, out = [pathlib.Path(x) for x in sys.argv[1:]]
if base.resolve() == out.resolve():
    raise SystemExit("output must not overwrite the original runner")
if hashlib.sha256(base.read_bytes()).hexdigest() != "24462c19bd256f7bdda55098d1a4e1c34bd93d08e1b04c74226197a2e5a8e1fa":
    raise SystemExit("requires pinned R6 runner")
src = base.read_text()
hook = """  const cpuProbe = process.env.ATOM3D_SUBMIT_PROBE === '1';
  let submitProbeResult = null, importProbeStart = null;
  if (cpuProbe) {
    const hook = () => {
      const p = globalThis.atom3dSubmitProbe = {long: [], pending: null, mouseAt: null};
      const observer = new PerformanceObserver(list => {
        for (const e of list.getEntries()) p.long.push([e.startTime,e.duration]);
      });
      observer.observe({type:'longtask', buffered:true});
      document.addEventListener('pointermove', e => {
        if(p.pending && p.mouseAt===null && e.target.id==='scene' && (e.buttons&1)) p.mouseAt=performance.now();
      }, true);
      const real = GPUQueue.prototype.submit;
      GPUQueue.prototype.submit = function(commands) {
        const begin = performance.now();
        const value = real.call(this,commands);
        if (p.pending && p.mouseAt!==null) {
          const pending=p.pending, mouseAt=p.mouseAt;
          p.pending=null; p.mouseAt=null; pending(begin-mouseAt);
        }
        return value;
      };
    };
    await send('Page.addScriptToEvaluateOnNewDocument', {source:'('+hook.toString()+')()'});
  }
"""
measure = """    if (cpuProbe) {
      const before = await js(`(()=>{const c=document.querySelector('#scene'),r=c.getBoundingClientRect();
        return {x:r.left+r.width/2,y:r.top+r.height/2,start:performance.now(),snapshot:+c.dataset.snapshotSequence,
          canvas:[c.width,c.height],dpr:devicePixelRatio};})()`);
      const {x,y} = before;
      const stable = 'new Promise(ok=>requestAnimationFrame(()=>requestAnimationFrame(()=>ok(true))))';
      const latencies = [];
      for (let i=0;i<40;i++){
        await js(stable);
        await send('Input.dispatchMouseEvent',{type:'mouseMoved',x,y,button:'none',buttons:0});
        await send('Input.dispatchMouseEvent',{type:'mousePressed',x,y,button:'left',buttons:1,clickCount:1});
        await js(`(()=>{const p=atom3dSubmitProbe;p.sample=new Promise((ok,bad)=>{
          const timer=setTimeout(()=>{p.pending=null;p.mouseAt=null;bad(Error('no GPU submit after real pointer move'));},1500);
          p.mouseAt=null;p.pending=d=>{clearTimeout(timer);ok(d);};
        }); return true;})()`);
        await sleep(i%8*2);
        const x1=x+(i%2?9:-9);
        await send('Input.dispatchMouseEvent',{type:'mouseMoved',x:x1,y,button:'left',buttons:1});
        latencies.push(await js('atom3dSubmitProbe.sample'));
        await send('Input.dispatchMouseEvent',{type:'mouseReleased',x:x1,y,button:'left',buttons:0,clickCount:1});
      }
      await js(stable);
      const after=await js(`({end:performance.now(),long:atom3dSubmitProbe.long,
        snapshot:+document.querySelector('#scene').dataset.snapshotSequence})`);
      const active = after.long.filter(([t])=>t >= before.start && t < after.end);
      const importing = after.long.filter(([t])=>t >= importProbeStart && t < importProbeEnd);
      const ordered = [...latencies].sort((a,b)=>a-b);
      assert.deepEqual(before.canvas,[1920,1080]);
      assert.equal(before.dpr,1);
      assert.equal(ordered.length,40);
      assert(ordered[0]>=0);
      assert(after.snapshot > before.snapshot + 8,'drag did not update Worker snapshots');
      submitProbeResult = {latenciesMs:latencies,p50:(ordered[19]+ordered[20])/2,p95:ordered[37],max:ordered.at(-1),
        windowMs:after.end-before.start,activeLongTasksMs:active.map(([,d])=>d),
        importLongTasksMs:importing.map(([,d])=>d)};
      console.log(JSON.stringify({submitProbeResult}));
    }
"""
def rep(a, b):
    global src
    assert src.count(a) == 1, a
    src = src.replace(a, b, 1)

key = "  await send('Page.navigate', { url });"
rep(key, hook+key)
rep('    const fileSelectionAt = performance.now();',
    '    if (cpuProbe) importProbeStart = await js("performance.now()");\n    const fileSelectionAt = performance.now();')
key = "    full = await metrics();"
rep(key, '    const importProbeEnd = cpuProbe ? await js("performance.now()") : null;\n'+key)
key = "\n  }\n  await finishRss('file');"
rep(key, '\n'+measure+key)
out.write_text(src)
