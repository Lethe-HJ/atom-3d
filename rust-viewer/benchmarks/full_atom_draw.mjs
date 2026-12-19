import { scanCoordinates } from './codec_scan.mjs';
// Local synthetic fixture generator + full draw capacity probe.
// No application shader or renderer change; the benchmark-only Rust feature
// pins one complete XYZ snapshot rather than selecting a camera-dependent LOD.
import assert from 'node:assert/strict';
import { createWriteStream } from 'node:fs';
import { once } from 'node:events';
import { writeFile, stat, mkdir } from 'node:fs/promises';
import { join } from 'node:path';

const NATIVE_STEP = [24576,65536,131072,262144,524288,1048576,2097152,4194304,10000000,20000000];
const FILE_LIMIT = 20000000;
const GRID_LIMIT = 1000000000;
async function fixture(root,n) {
  const file=join(root,`all-atoms-${n}.xyz`);
  const columns=Math.ceil(Math.sqrt(n)), rows=Math.ceil(n/columns);
  const out=createWriteStream(file,{flags:'wx'});
  const completed=once(out,'finish');
  const write=async s=>{if(!out.write(s))await once(out,'drain');};
  await write(`${n}\nInteger square grid in the XY plane, z=0, no cell or bonds\n`);
  for(let row=0;row<rows;row++){
    const count=Math.min(columns,n-row*columns);
    const y=2*row-(rows-1);
    let text='';
    for(let i=0;i<count;i++) text+=`C ${2*i-(count-1)} ${y} 0\n`;
    await write(text);
  }
  out.end();
  await completed;
  return { file, bytes:(await stat(file)).size, columns, rows };
}

export async function runFullDraw({ root, url, js, poll, send, choose, metrics, adapter, native, unexpected }) {
  const [w,h]=native?[1920,1080]:[1280,720];
  const grid=process.env.ATOM3D_FULL_DRAW_GRID==='1';
  const coarse=(process.env.ATOM3D_FULL_DRAW_STEPS||NATIVE_STEP.join(',')).split(',').map(Number);
  const exhaustive=process.env.ATOM3D_FULL_DRAW_EXHAUSTIVE==='1';
  const refine=exhaustive||process.env.ATOM3D_FULL_DRAW_REFINE==='0'?0:3;
  const seconds=Number(process.env.ATOM3D_FULL_DRAW_SECONDS||'4');
  const target=Number(process.env.ATOM3D_FULL_DRAW_TARGET||'58.8');
  const p95Limit=20.83, drainLimit=1000/30;
  assert(seconds>=2&&seconds<=20);
  assert(coarse.every((n,i)=>Number.isSafeInteger(n)&&n>0&&n<=(grid?GRID_LIMIT:FILE_LIMIT)&&(!i||n>coarse[i-1])));
  const mode=process.env.ATOM3D_FULL_DRAW_MODE||'full';
  assert(['full','release-lod'].includes(mode));
  const variant=process.env.ATOM3D_FULL_DRAW_VARIANT||'original';
  const vertices={original:6,strip:4,points:1,raster:3,'raster-direct':3,'raster-points':3,
    'raster-grid':3,'raster-grid-early':3,'raster-grid-reverse':3, 'raster-index':3, 'raster-index-tiled':3, 'raster-index-early':3, 'raster-js-xyz':3,'raster-js-xyz-packed':3}[variant];
  const packedXYZ=variant==='raster-js-xyz-packed';
  const jsXYZ=variant==='raster-js-xyz'||packedXYZ;
  const codecQA=process.env.ATOM3D_CODEC_QA==='1';
  const scan=process.env.ATOM3D_CODEC_SCAN==='1';
  assert(!scan || jsXYZ);
  assert(!codecQA || (jsXYZ && coarse.length===1 && coarse[0] <= 50000));
  assert(!jsXYZ || grid);
  const indexed=variant.startsWith('raster-index');
  assert(!indexed || grid);
  const stride=jsXYZ?6:indexed?0:variant.startsWith('raster-grid')?4:16;
  assert(!grid || (mode==='full' && computeVariant(variant)));
  function computeVariant(name){return name.startsWith('raster') && name!=='raster-points';}
  const compute=variant.startsWith('raster');
  assert(vertices);
  const canvas='document.getElementById("scene")';
  const results=[], fixtures=new Map();
  const captureDir=process.env.ATOM3D_FULL_DRAW_CAPTURE_DIR;
  if(captureDir) await mkdir(captureDir,{recursive:true});
  await send('Page.addScriptToEvaluateOnNewDocument',{source:`(() => {
    window.fullDrawBindings=[]; window.fullDrawGpuErrors=[]; window.fullDrawQABuffers=[];
    const groups=new WeakMap();
    if (${codecQA} && typeof GPUComputePassEncoder !== 'undefined') {
      const set=GPUComputePassEncoder.prototype.setBindGroup;
      const dispatch=GPUComputePassEncoder.prototype.dispatchWorkgroups;
      const bound=new WeakMap();
      window.codecDispatch=[];
      GPUComputePassEncoder.prototype.setBindGroup=function(i,g,...rest){
        if(i===0) bound.set(this,groups.get(g));
        return set.call(this,i,g,...rest);
      };
      GPUComputePassEncoder.prototype.dispatchWorkgroups=function(x,y,z){
        if(bound.get(this)) codecDispatch.push([bound.get(this),x,y??1,z??1]);
        return dispatch.call(this,x,y,z);
      };
    }
    if (typeof GPUDevice === 'undefined') return;
    const original=GPUDevice.prototype.createBindGroup, devices=new WeakSet(), sources=new WeakMap();
    let nextSource=0;
    GPUDevice.prototype.createBindGroup=function(d){
      if(!devices.has(this)){
        devices.add(this);
        this.addEventListener('uncapturederror',e=>fullDrawGpuErrors.push(String(e.error?.message)));
      }
      if(d.label?.startsWith('complete atom range')){
        const {buffer,offset,size}=d.entries.find(e=>e.binding===2).resource;
        const [,base,count]=d.label.split('@');
        if(!sources.has(buffer)) sources.set(buffer,nextSource++);
        fullDrawBindings.push([base===undefined?Number(offset??0):Number(base)*${stride},Number(size),
          Number(offset??0),buffer.size,base!==undefined,sources.get(buffer),Number(base),Number(count)]);
      }
      const group=original.call(this,d);
      if (${codecQA||scan} && d.label?.startsWith('complete atom range')){
        const [,base,count]=d.label.split('@');
        const atoms=d.entries.find(e=>e.binding===2).resource.buffer;
        const pixels=d.entries.find(e=>e.binding===3).resource.buffer;
        const row=fullDrawQABuffers.length+1;
        groups.set(group,row);
        fullDrawQABuffers.push({base:+base,count:+count,device:this,atoms,pixels});
      }
      return group;
    };
  })()`});
  async function measure(n) {
    let spec={bytes:null,rows:null,columns:null};
    const page=new URL(grid?'grid_bench.html':url,url);
    page.searchParams.set('fullDrawVariant',variant);
    if(grid) {
      if(process.env.ATOM3D_GRID_FIXTURE) page.searchParams.set('fixture',process.env.ATOM3D_GRID_FIXTURE);
      for (const [k,val] of Object.entries({count:n,w,h})) page.searchParams.set(k,String(val));
    } else {
      if(!fixtures.has(n)) fixtures.set(n,await fixture(root,n));
      spec=fixtures.get(n);
    }
    await send('Page.navigate',{url:page.href});
    const expected=mode==='full'?n:Math.min(24576,n);
    let chunkAtoms=2097152;
    if(grid) {
      await poll(canvas+`?.dataset.gridAtoms === "${n}"`,jsXYZ?240000:120000);
      chunkAtoms=Number(await js(canvas+'.dataset.chunkAtoms'));
      assert(Number.isSafeInteger(chunkAtoms) && chunkAtoms%128===0);
      spec.columns=Number(await js(canvas+'.dataset.gridCols'));
      spec.rows=Number(await js(canvas+'.dataset.gridRows'));
      assert(Number.isSafeInteger(spec.columns) && spec.columns>0 && Math.ceil(n/spec.columns)===spec.rows);
    } else {
      await poll('document.querySelector("#file") && !document.querySelector("#file").disabled');
      await js(canvas + '.style.cssText="position:fixed;left:0;top:0;width:'+w+'px;height:'+h+'px"');
      await poll(canvas+'.width === '+w+' && '+canvas+'.height === '+h);
      await choose(spec.file,'#file');
      await poll(canvas+`.dataset.importState === "complete" && ${canvas}.dataset.importFirstPreviewMs`,120000);
      const ready=await metrics();
      assert.equal(Number(ready.importDeclared),n);
      assert.equal(Number(ready.importDrawn),expected,'not the requested test build/LOD mode');
    }
    async function resident() {
      if(!jsXYZ) return null;
      const r=await js(`(() => {
        const chunks=window.atom3dJsCoordinates;
        const count=chunks.reduce((n,a)=>n+a.byteLength,0);
        return {bytes:count,chunks:chunks.length,setupMs:Number(document.getElementById("scene").dataset.gridSetupMs),
          valid:Object.isFrozen(chunks)&&chunks.every(a=>a instanceof Int16Array&&a.byteOffset===0&&a.length%3===0&&a.buffer.byteLength===a.byteLength)&&new Set(chunks.map(a=>a.buffer)).size===chunks.length};
      })()`);
      assert.equal(r.valid,true,"missing JS-owned XYZ backing arrays");
      assert.equal(r.bytes,6*expected,"JS coordinate bytes changed");
      assert.equal(r.chunks,Math.ceil(expected/chunkAtoms));
      return r;
    }
    const jsResident=await resident();
    let gpuBytes=null;
    if(compute && !indexed) {
      const bindings=await js('fullDrawBindings');
      let end=0, logical=0;
      const sourceEnds=new Map();
      for (const [offset,bytes,actualOffset,capacity,separate,id,base,count] of bindings) {
        assert.equal(actualOffset,sourceEnds.get(id)??0,"gap or overlap in a physical buffer");
        sourceEnds.set(id,actualOffset+bytes);
        assert(actualOffset+bytes<=capacity);
        if(separate) assert(actualOffset===0 && bytes===capacity);
        else assert.equal(actualOffset,offset);
        if(packedXYZ) {
          assert(separate && Number.isSafeInteger(count));
          assert.equal(base,logical);
          assert.equal(count,Math.min(chunkAtoms,expected-logical));
          logical+=count;
        } else assert.equal(offset,end,'full raster binding has a gap or overlap');
        assert(Number.isSafeInteger(bytes) && bytes>0 && bytes%4===0);
        if(!jsXYZ) assert.equal(bytes%stride,0);
        end+=bytes;
      }
      if (packedXYZ) assert.equal(logical,expected,'incomplete logical XYZ coverage');
      else assert.equal(end,jsXYZ?Math.ceil(expected*stride/4)*4:expected*stride,'not every atom is in the GPU dispatch inputs');
      gpuBytes=end;
      assert.equal(bindings.length,Math.ceil(expected/chunkAtoms));
    }
    const qa=codecQA?await js(`(async()=>{
      const b=fullDrawQABuffers;
      const initial=codecDispatch.slice();
      if(b.length!==1 || b[0].base!==0 || b[0].count!==${expected} ||
        JSON.stringify(initial)!==JSON.stringify([[1,Math.ceil(${expected}/128),1,1]])) throw Error('Wrong binding/dispatch identity');
      const {device:d,atoms,pixels,count}=b[0];
      d.pushErrorScope('validation');
      const read=async (source)=>{
        const dest=d.createBuffer({size:source.size,usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.MAP_READ});
        try{
          const c=d.createCommandEncoder();
          c.copyBufferToBuffer(source,0,dest,0,source.size);
          d.queue.submit([c.finish()]);
          await dest.mapAsync(GPUMapMode.READ);
          return dest.getMappedRange().slice(0);
        }finally{dest.destroy()}
      };
      const pixelData=await read(pixels);
      const covered=new Uint32Array(pixelData).reduce((n,key)=>n+(key!==0),0);
      if(!covered) throw Error('Empty pixel buffer');
      const hash=Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',pixelData)),x=>x.toString(16).padStart(2,'0')).join('');
      let checked=0;
      if(${packedXYZ}){
        const module=d.createShaderModule({code:await (await fetch('./full_grid_raster.wgsl')).text()});
        const p=await d.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'grid_xyz_unpack_check'}});
        const padded=Math.ceil(count/128)*128;
        const dest=d.createBuffer({size:padded*16,usage:GPUBufferUsage.STORAGE|GPUBufferUsage.COPY_SRC});
        try{
          const bind=d.createBindGroup({layout:p.getBindGroupLayout(0),entries:[
            {binding:2,resource:{buffer:atoms}}, {binding:4,resource:{buffer:dest}}
          ]});
          const enc=d.createCommandEncoder();const pass=enc.beginComputePass();
          pass.setPipeline(p);pass.setBindGroup(0,bind);pass.dispatchWorkgroups(padded/128);pass.end();
          d.queue.submit([enc.finish()]);
          const xyz=new Int32Array(await read(dest));
          const source=atom3dJsCoordinates[0];
          for(let i=0;i<count;i++){
            for(let j=0;j<3;j++) if(xyz[4*i+j]!==source[3*i+j]) throw Error('Decode mismatch '+i+':'+j);
            if(xyz[4*i+3]!==1) throw Error('Undrawn record '+i);
            checked++;
          }
          for(let i=count;i<padded;i++) if(xyz[4*i+3]!==0) throw Error('Padding rendered '+i);
        }finally{dest.destroy()}
      }
      const error=await d.popErrorScope();
      if(error) throw Error(error.message);
      return {hash,covered,checked,initial};
    })()`):null;
    if(captureDir) {
      await js('new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done)))');
      const {data}=await send('Page.captureScreenshot',{format:'png',clip:{
        x:w*0.20,y:h*0.15,width:w*0.60,height:h*0.70,scale:1
      },captureBeyondViewport:true});
      await writeFile(join(captureDir,`${variant}-${n}.png`),Buffer.from(data,'base64'));
    }
    const dispatch=indexed ? [Math.ceil(spec.columns/128),spec.rows,1] : null;
    const raw=await js(`(async () => {
      const c=document.getElementById('scene');
      const originalDraw=GPURenderPassEncoder.prototype.draw, originalSubmit=GPUQueue.prototype.submit;
      const originalEncoder=GPUDevice.prototype.createCommandEncoder;
      const originalDispatch=GPUComputePassEncoder.prototype.dispatchWorkgroups;
      const expectedDispatch=${JSON.stringify(dispatch)};
      const controlCompute=${compute};
      GPUComputePassEncoder.prototype.dispatchWorkgroups=function(groups,y,z) {
        if(controlCompute&&control.on){
          if(expectedDispatch && (groups!==expectedDispatch[0]||y!==expectedDispatch[1]||z!==expectedDispatch[2])) control.badDispatch++;
          control.draw+=groups*(y??1)*(z??1);control.drawCalls++;
        }
        return originalDispatch.call(this,groups,y,z);
      };
      const control={on:false, draw:0, times:[], counts:[], queue:null, drawCalls:0, device:null, badDispatch:0};
      GPUDevice.prototype.createCommandEncoder=function(...args) {
        control.device=this;
        return originalEncoder.apply(this,args);
      };
      GPURenderPassEncoder.prototype.draw=function(vertices, instances, ...tail){
        if (!controlCompute && control.on && vertices===${vertices}) {control.draw+=instances;control.drawCalls++;}
        return originalDraw.call(this,vertices,instances,...tail);
      };
      GPUQueue.prototype.submit=function(...args) {
        const r=originalSubmit.apply(this,args);
        control.queue=this;
        if (control.on && control.drawCalls) {
          control.times.push(performance.now()); control.counts.push(control.draw);
          control.draw=0;control.drawCalls=0;
        }
        return r;
      };
      const input=(i) => c.dispatchEvent(new KeyboardEvent('keydown',{
        key:i%2===0?'ArrowRight':'ArrowLeft',bubbles:true
      }));
      const raf=()=>new Promise(done=>requestAnimationFrame(done));
      const turn=async (ms)=>{
        let i=0;const start=await raf();let last=start;
        while(last-start<ms){input(i++);last=await raf();}
        return {start,end:last,commands:i};
      };
      // Completion fallback when onSubmittedWorkDone is unavailable in a headless
      // backend. Mapping a tiny cleared buffer fences all earlier same-queue work.
      const fence=async()=>{
        try {
          await control.queue.onSubmittedWorkDone();
          return 'queue';
        } catch (_) {
          const d=control.device;
          let buffer;
          try {
            buffer=d.createBuffer({size:4,usage:GPUBufferUsage.MAP_READ|GPUBufferUsage.COPY_DST});
            const enc=d.createCommandEncoder(); enc.clearBuffer(buffer);
            control.queue.submit([enc.finish()]);
            await buffer.mapAsync(GPUMapMode.READ);
            return 'readback';
          } catch(e) {
            return 'unavailable: '+e.name;
          } finally {buffer?.destroy();}
        }
      };
      const drain=()=>Promise.race([fence(),
          new Promise((_,bad)=>setTimeout(()=>bad(Error('GPU queue did not drain')),8000))]);
      try {
        await turn(1200);
        if(!control.queue) throw Error('No warm-up GPU submission');
        await drain();
        control.on=true;
        const window=await turn(${seconds*1000});
        control.on=false;
        const beforeDrain=performance.now();
        const completion=await drain();
        return {window,times:control.times,counts:control.counts,completion,badDispatch:control.badDispatch,
          drainMs:performance.now()-beforeDrain,drawn:c.dataset.gridAtoms??c.dataset.importDrawn};
      } finally {
        GPUComputePassEncoder.prototype.dispatchWorkgroups=originalDispatch;
        GPUDevice.prototype.createCommandEncoder=originalEncoder;
        GPURenderPassEncoder.prototype.draw=originalDraw;
        GPUQueue.prototype.submit=originalSubmit;
      }
    })()`);
    const {start,end,commands}=raw.window;
    const times=raw.times.filter(t=>t>=start && t<=end);
    assert.equal(raw.counts.length,raw.times.length);
    assert(raw.counts.length>=2,'no actual draw calls observed');
    assert.equal(raw.badDispatch,0,"grid warp dimension mismatch");
    const units=indexed?dispatch[0]*dispatch[1]:compute?Math.ceil(expected/128):expected;
    assert(raw.counts.every(n=>n===units),`a frame did not draw exactly ${expected}: ${raw.counts.find(n=>n!==expected)}`);
    assert.equal(Number(raw.drawn),expected);
    const intervals=times.slice(1).map((v,i)=>v-times[i]).sort((a,b)=>a-b);
    const p95=intervals[Math.ceil(intervals.length*.95)-1];
    const wall=end-start;
    const fps=times.length*1000/wall;
    const drainedFps=raw.completion.startsWith("unavailable")?null:times.length*1000/(wall+raw.drainMs);
    assert.deepEqual(await js('fullDrawGpuErrors'),[],'uncaptured WebGPU error');
    assert.deepEqual(await resident(),jsResident,"JS backing arrays must survive the timing and fence");
    const decodeScan=scan?await js(`(${scanCoordinates.toString()})(${packedXYZ},${expected})`):null;
    assert.deepEqual(await js('fullDrawGpuErrors'),[],'uncaptured WebGPU error after scan');
    assert.deepEqual(await resident(),jsResident,'scan did not retain the source coordinates');
    const row={atoms:n,jsResident,gpuBytes,qa,decodeScan,instances:expected,geometry:variant,groups:compute?units:null,width:w,height:h,frames:times.length,commands,fps,drainedFps,p95,
      completion:raw.completion,drainMs:raw.drainMs,pass:drainedFps!==null&&drainedFps>=target&&p95<=p95Limit&&raw.drainMs<=drainLimit,gpuBindings:compute?await js("fullDrawBindings"):null,fixture:jsXYZ?"retained JS Int16Array XYZ; no file import":indexed?"implicit integer C grid; no file import":grid?"explicit generated C grid; no file import":"XYZ file",gridDispatch:dispatch,atomStride:stride,fixtureBytes:spec.bytes,rows:spec.rows,columns:spec.columns};
    results.push(row);
    console.log(JSON.stringify({fullDrawCase:row}));
    return row;
  }
  let good=0,bad=null;
  for(const n of coarse){
    const r=await measure(n);
    if(r.pass)good=Math.max(good,n);else{bad??=n;if(!exhaustive)break;}
  }
  if(good&&bad&&refine>0&&mode==='full'){
    for(let i=0;i<refine;i++){
      const n=Math.round((good+bad)/2048)*1024;
      if(n<=good||n>=bad)break;
      const r=await measure(n);
      if(r.pass)good=n;else bad=n;
    }
    // Repeat the exact boundary cases twice at unchanged geometry and resolution.
    for(let i=0;i<2&&refine>0;i++){await measure(good);await measure(bad);}
  }
  assert.equal(unexpected.length,0,unexpected.join('\n'));
  const summary={mode,variant,native,adapter,device:[w,h],target,p95Limit,drainLimit,seconds,
    good,bad,validatedGood:good&&results.filter(r=>r.atoms===good).every(r=>r.pass),
    validatedBad:bad&&results.filter(r=>r.atoms===bad).every(r=>!r.pass),
    reference:'Grid normalized to sphere radius <=0.90 by the viewer, atom radius <=0.042, orthographic vertical half extent 1.10. All billboards stay inside the viewport, but very dense grids can overlap in pixels. No bonds, cell, mesh, or HUD.',
    results};
  await writeFile(process.env.ATOM3D_FULL_DRAW_RESULT,JSON.stringify(summary,null,2)+'\n');
  console.log(JSON.stringify({fullDrawSummary:{good,bad,validatedGood:summary.validatedGood,validatedBad:summary.validatedBad}}));
}
