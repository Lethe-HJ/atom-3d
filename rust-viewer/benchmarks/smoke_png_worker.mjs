// Usage: node benchmarks/smoke_png_worker.mjs CHROME_HEADLESS http://127.0.0.1:PORT/atom-3d/
// Tests the actual WebAssembly encoding Worker, not the future wgpu export pass.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, rm, mkdir, readdir, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const [chrome, url] = process.argv.slice(2);
assert(chrome && new URL(url).hostname === '127.0.0.1');
const profile = await mkdtemp(join(tmpdir(), 'atom3d-png-'));
const native = process.env.ATOM3D_NATIVE_CHROME === '1';
const child = spawn(chrome, [
  ...(native ? ['--headless=new','--force-device-scale-factor=1'] :
    ['--headless','--no-sandbox','--disable-dev-shm-usage','--use-angle=swiftshader','--enable-unsafe-swiftshader']),
  '--enable-unsafe-webgpu','--no-first-run','--remote-debugging-port=0',
  '--user-data-dir='+profile,'about:blank',
], {stdio:['ignore','ignore','pipe']});
let socket;
try {
  const port = await new Promise((resolve,reject)=>{
    const timer = setTimeout(()=>reject(Error('Chrome CDP timeout')),8000);
    let output='';
    child.stderr.on('data',b=>{
      output+=b;
      const m=output.match(/DevTools listening on ws:\/\/[^:]+:(\d+)/);
      if (m) {clearTimeout(timer);resolve(m[1]);}
    });
    child.once('error',reject);
  });
  const targets = await (await fetch('http://127.0.0.1:'+port+'/json/list')).json();
  socket=new WebSocket(targets.find(x=>x.type==='page').webSocketDebuggerUrl);
  await once(socket,'open');
  const pending=new Map();let id=0;
  const requests=[], responses=[];
  socket.onmessage=({data})=>{
    const msg=JSON.parse(data);
    if (msg.method==='Network.requestWillBeSent') requests.push(msg.params.request.url);
    if (msg.method==='Network.responseReceived') responses.push(msg.params.response);
    if (msg.method==='Runtime.consoleAPICalled' && msg.params.type==='error') console.error(msg.params.args.map(x=>x.value??x.description).join(' '));
    const call=pending.get(msg.id);
    if(call){pending.delete(msg.id);clearTimeout(call.timer);if(msg.error)call.reject(Error(msg.error.message));else call.resolve(msg.result);}
  };
  const send=(method,params={})=>new Promise((resolve,reject)=>{
    const query=++id;
    const timer=setTimeout(()=>{pending.delete(query);reject(Error(method+' timeout'));},12000);
    pending.set(query,{resolve,reject,timer});
    socket.send(JSON.stringify({id:query,method,params}));
  });
  const evaluate=async expression=>{
    const r=await send('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true});
    if(r.exceptionDetails) throw Error(r.result.description||r.exceptionDetails.text);
    return r.result.value;
  };
  await send('Network.enable');
  await send('Runtime.enable');
  if (process.env.ATOM3D_GPU_CAPTURE_DETACHED === '1') {
    await send('Page.enable');
    await send('Page.addScriptToEvaluateOnNewDocument', {source:'window.__atom3dCaptureDetached=true;'});
  }
  if (process.env.ATOM3D_PNG_UI_NARROW === '1') {
    await send('Emulation.setDeviceMetricsOverride',{width:390,height:844,deviceScaleFactor:1,mobile:false});
  }
  await send('Page.navigate',{url});
  const ready = '!!document.querySelector("#file") && !document.querySelector("#file").disabled';
  for(let i=0;i<100&&!await evaluate(ready);i++){
    await new Promise(r=>setTimeout(r,50));
  }
  assert.equal(await evaluate(ready),true);
  assert.match(await evaluate('document.querySelector("#structure").textContent'), /28/);
  if (process.env.ATOM3D_PRECOMPRESSED_UI === '1') {
    const entry = responses.find(x=>new URL(x.url).pathname.endsWith('/pkg/atom3d_bg.wasm'));
    assert(entry,'viewer WASM response was not observed');
    const headers = Object.fromEntries(Object.entries(entry.headers).map(([k,v])=>[k.toLowerCase(),v]));
    assert.equal(headers['content-encoding'],'gzip');
    assert(Number(headers['content-length']) > 0 && Number(headers['content-length']) < 220000);
    console.log('Startup loaded the original WASM through '+headers['content-length']+' gzip bytes.');
  }

  if (process.env.ATOM3D_GPU_CAPTURE === '1') {
    await evaluate(`(()=>{
      window.captureValidation=[];
      const original=GPUBuffer.prototype.mapAsync;
      GPUBuffer.prototype.mapAsync=function(...args){
        return original.apply(this,args).catch(e=>{window.captureValidation.push(String(e));throw e;});
      };
      const make=GPUDevice.prototype.createBuffer,devices=new WeakSet();
      GPUDevice.prototype.createBuffer=function(...args){
        if(!devices.has(this)){
          this.addEventListener('uncapturederror',e=>window.captureValidation.push(e.error?.message));
          devices.add(this);
        }
        return make.apply(this,args);
      };
    })()`);
  }

  const encoderAsset=/image-export-worker|pkg\/image_export/;
  assert(!requests.some(x=>encoderAsset.test(x)||/image-export-ui|interface-worker|pkg\/interface/.test(x)),'Optional assets loaded during startup');
  if (process.env.ATOM3D_GPU_PNG_UI === '1') {
    const el = id => 'document.getElementById(' + JSON.stringify(id) + ')';
    const wait = async expression => {
      for (let i=0;i<175;i++) {
        if (await evaluate(expression)) return;
        await new Promise(r=>setTimeout(r,25));
      }
      throw Error('PNG UI timeout: '+expression+' / '+await evaluate(el('png-status')+'.textContent'));
    };
    const start=el('png-prepare'), save=el('png-save'), cancel=el('png-cancel');
    const note=el('png-status'), canvas=el('scene');
    const state=await evaluate('['+canvas+'.width,'+canvas+'.height,'+el('selection')+'.textContent]');
    await evaluate(el('png-menu')+'.showPopover()');
    await wait('!'+start+'.disabled');
    await evaluate(el('png-scale')+'.value="2";'+el('png-transparent')+'.checked=true;');
    assert(!requests.some(x=>encoderAsset.test(x)),'opening options should not load the encoder');
    if (process.env.ATOM3D_PNG_UI_NARROW === '1') {
      assert(await evaluate('document.documentElement.scrollWidth <= innerWidth'));
      assert(await evaluate('(()=>{const r=document.querySelector("#png-menu").getBoundingClientRect();return r.left>=0&&r.right<=innerWidth;})()'));
    }

    await evaluate(start+'.click()');
    await wait('!'+save+'.disabled && '+note+'.textContent.includes("PNG 已准备")');
    assert.match(await evaluate(note+'.textContent'),new RegExp(state[0]*2+' × '+state[1]*2));
    assert.deepEqual(await evaluate('['+canvas+'.width,'+canvas+'.height,'+el('selection')+'.textContent]'),state);
    const downloads = join(profile,'downloads');
    await mkdir(downloads);
    await send('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:downloads});
    await evaluate(save+'.click()');
    let output;
    for(let i=0;i<150 && !output;i++){
      output=(await readdir(downloads)).find(x=>x.endsWith('.png'));
      if(!output) await new Promise(r=>setTimeout(r,25));
    }
    assert.equal(output,'atom-3d-'+state[0]*2+'x'+state[1]*2+'.png');
    const png=await readFile(join(downloads,output));
    assert.deepEqual([...png.slice(0,8)],[137,80,78,71,13,10,26,10]);
    assert.equal(png.readUInt32BE(16),state[0]*2);
    assert.equal(png.readUInt32BE(20),state[1]*2);

    // Probe-only GPU failure versus production stale-option failure. Both
    // must reject before offering a PNG, without changing the scene.
    const production=process.env.ATOM3D_PNG_PRODUCTION==='1';
    await evaluate(canvas+`.addEventListener('atom3d-image-capture',()=>{
      ${production?'window.__atom3dPngProbeRequest.baseWidth--;':'window.__atom3dPngProbeRequest.forceError=true;'}
    },{once:true});`+start+'.click()');
    await wait('!'+start+'.disabled && '+save+'.disabled && '+note+'.textContent.includes("'+(production?'重新确认':'无法绘制')+'")');
    assert.equal((await readdir(downloads)).length,1);
    assert.deepEqual(await evaluate('['+canvas+'.width,'+canvas+'.height,'+el('selection')+'.textContent]'),state);

    // Hold a reply across cancel and immediate retry. The old callback is
    // intentionally invoked even though its Worker was terminated.
    await evaluate(`(()=>{
      const Original=window.Worker;
      let hold=true;
      window.Worker=class extends Original{
        constructor(url,...rest){super(url,...rest);this.png=String(url).endsWith('/image-export-worker.js');}
        postMessage(...args){
          if (!this.png || !hold) return super.postMessage(...args);
          hold=false;
          const late=this.onmessage;
          window.latePng=()=>late({data:{id:args[0].id,kind:'png-ready',png:Uint8Array.of(1)}});
        }
      };
    })()`);
    await evaluate(start+'.click()');
    await wait('typeof window.latePng==="function" && !'+cancel+'.disabled');
    await evaluate(cancel+'.click();'+el('png-scale')+'.value="1";'+start+'.click()');
    await evaluate('window.latePng()');
    await wait('!'+save+'.disabled && '+note+'.textContent.includes("PNG 已准备")');
    assert.match(await evaluate(note+'.textContent'),new RegExp(state[0]+' × '+state[1]));
    assert.equal((await readdir(downloads)).length,1);
    console.log('PNG UI: actual 2× download, '+(production?'stale options rejected':'isolated rejected copy')+', canceled stale encode ignored, 1× retry ready.');
    assert.equal(await evaluate(el('png-coverage')+'.hidden'),true);
    if (process.env.PNG_COVERAGE_FIXTURE) {
      await evaluate(el('png-menu')+'.hidePopover()');
      await send('DOM.enable');
      const root = (await send('DOM.getDocument')).root.nodeId;
      const file = (await send('DOM.querySelector',{nodeId:root,selector:'#file'})).nodeId;
      await send('DOM.setFileInputFiles',{nodeId:file,files:[process.env.PNG_COVERAGE_FIXTURE]});
      await wait(el('structure')+'.textContent.includes("10000000/10000000")');
      await evaluate(el('png-menu')+'.showPopover()');
      await wait('!'+start+'.disabled');
      await evaluate(`(()=>{
        const Base=window.Worker;
        window.restoreCoverageWorker=()=>{window.Worker=Base;};
        window.Worker=class extends Base {
          constructor(url,...args){super(url,...args);this.isPng=String(url).endsWith('/image-export-worker.js');}
          postMessage(data,...args){
            if(!this.isPng) return super.postMessage(data,...args);
            window.coverageResult={drawn:data.drawn,total:data.total};
            window.resumeCoveragePng=()=>super.postMessage(data,...args);
          }
        };
      })()`);
      await evaluate(el('png-scale')+'.value="2";'+start+'.click()');
      await wait('typeof window.resumeCoveragePng==="function"');
      const captured=await evaluate('window.coverageResult');
      assert.equal(captured.total,10000000);
      assert(captured.drawn>0 && captured.drawn<captured.total);
      const coverageText=await evaluate(el('png-coverage')+'.textContent');
      assert.match(coverageText,/10,000,000.*提高分辨率不会补绘/);
      await evaluate(el('png-menu')+'.hidePopover();'+el('demo')+'.click()');
      await wait(el('structure')+'.textContent.includes("LiFePO₄")');
      await evaluate('window.resumeCoveragePng();window.restoreCoverageWorker()');
      await wait('!'+save+'.disabled && '+note+'.textContent.includes("PNG 已准备")');
      assert.equal(await evaluate(el('png-coverage')+'.textContent'),coverageText);
      console.log('PNG coverage: frozen sampled 10M atom draw despite structure replacement', captured);
      await evaluate(el('repeat-71')+'.click()');
      await wait(el('structure')+'.textContent.includes("10021508")');
      await evaluate(el('png-menu')+'.showPopover()');
      await wait('!'+start+'.disabled');
      await evaluate(el('png-scale')+'.value="1";'+start+'.click()');
      await wait('!'+save+'.disabled && '+note+'.textContent.includes("PNG 已准备")');
      assert.match(await evaluate(el('png-coverage')+'.textContent'),/10,021,508 个虚拟原子/);
      console.log('PNG coverage: virtual supercell uses logical atom denominator.');

    }

  }
  const output=await evaluate(String.raw`(async()=>{
    const w=new Worker('./image-export-worker.js',{type:'module'});
    try {
      const width=1001,height=563,row=width*4,stride=4096;
      const pixels=new Uint8Array(stride*(height-1)+row);
      pixels.set([0,0,128,128],0);
      pixels.set([5,25,100,255],(height-1)*stride+(width-1)*4);
      const png=await new Promise((ok,bad)=>{
        w.onmessage=({data})=>data.kind==='png-ready'&&data.id===1?ok(data.png):bad(Error(data.error));
        w.onerror=bad;
        w.postMessage({id:1,width,height,samples:1,bgra:true,srgb:false,pixels},[pixels.buffer]);
      });
      const image=await createImageBitmap(new Blob([png],{type:'image/png'}));
      const canvas=new OffscreenCanvas(width,height),c=canvas.getContext('2d',{willReadFrequently:true});
      c.drawImage(image,0,0);
      const sample=(x,y)=>Array.from(c.getImageData(x,y,1,1).data);
      const opaque=sample(width-1,height-1),transparent=sample(20,20),half=sample(0,0);
      image.close();
      return {size:[width,height],header:[...png.slice(0,8)],opaque,transparent,half};
    }finally{w.terminate();}
  })()`);
  assert.deepEqual(output.size,[1001,563]);
  assert.deepEqual(output.header,[137,80,78,71,13,10,26,10]);
  assert.deepEqual(output.opaque,[100,25,5,255]);
  assert.deepEqual(output.transparent,[0,0,0,0]);
  assert.deepEqual(output.half,[255,0,0,128]);
  assert(requests.some(x=>x.endsWith('/image-export-worker.js')));
  console.log('PNG Worker: no startup request; real 1001×563 PNG decoded with asymmetric rows, BGRA and alpha correct.');
  if (process.env.ATOM3D_GPU_CAPTURE === '1') {
    const actual = await evaluate(String.raw`(async()=>{
      const canvas=document.querySelector('#scene');
      const cell=document.querySelector('#lattice-visible');
      const summary=()=>[canvas.width,canvas.height,document.querySelector('#selection').textContent,cell.checked];
      const before=summary();
      const requestDraw=()=>{cell.click();cell.click();};
      const take=async(id,scale,transparent)=>{
        window.__atom3dPngProbeRequest={id,scale,transparent};
        requestDraw();
        let capture;
        for(let i=0;i<300;i++){
          await new Promise(r=>setTimeout(r,20));
          if(window.__atom3dPngProbeResult?.id===id){
            capture=window.__atom3dPngProbeResult;
            window.__atom3dPngProbeResult=undefined;
            break;
          }
        }
        if(!capture || capture.error) throw Error((capture?.error||'actual wgpu capture timeout')+' / '+document.querySelector('#status')?.textContent+' / '+JSON.stringify(window.captureValidation));
        const w=new Worker('./image-export-worker.js',{type:'module'});
        try{
          const png=await new Promise((ok,bad)=>{
            w.onmessage=({data})=>data.kind==='png-ready'&&data.id===id?ok(data.png):bad(Error(data.error));
            w.onerror=()=>bad(Error('cannot start PNG Worker'));
            w.postMessage(capture,[capture.pixels.buffer]);
          });
          const bitmap=await createImageBitmap(new Blob([png],{type:'image/png'}));
          const hidden=new OffscreenCanvas(bitmap.width,bitmap.height);
          const ctx=hidden.getContext('2d',{willReadFrequently:true});
          ctx.drawImage(bitmap,0,0);
          bitmap.close();
          return {size:[hidden.width,hidden.height],rgba:ctx.getImageData(0,0,hidden.width,hidden.height).data};
        }finally{w.terminate();}
      };
      const one=await take(10,1,true);
      const opaque=await take(11,1,false);
      const two=await take(12,2,true);
      let visible=0,foregroundDiff=0,transparent=0,visible2=0,badOpaqueAlpha=0;
      for(let i=0;i<one.rgba.length;i+=4){
        if(one.rgba[i+3]===0) transparent++;
        if(one.rgba[i+3]===255){
          visible++;
          if(one.rgba.slice(i,i+4).some((x,c)=>x!==opaque.rgba[i+c])) foregroundDiff++;
        }
        if(opaque.rgba[i+3]!==255) badOpaqueAlpha++;
      }
      for(let i=3;i<two.rgba.length;i+=4) if(two.rgba[i]===255) visible2++;
      return {before,after:summary(),size:one.size,opaqueSize:opaque.size,high:two.size,
        visible,visible2,transparent,foregroundDiff,badOpaqueAlpha,
        corner:[...one.rgba.slice(0,4)]};
    })()`);
    assert.deepEqual(actual.before,actual.after,'capture changed the live canvas, cell visibility or selection');
    assert.deepEqual(actual.size,actual.before.slice(0,2));
    assert.deepEqual(actual.opaqueSize,actual.size);
    assert.deepEqual(actual.high,actual.size.map(x=>2*x));
    assert.deepEqual(actual.corner,[0,0,0,0]);
    assert.equal(actual.badOpaqueAlpha,0);
    assert.equal(actual.foregroundDiff,0,'opaque foreground changed against a different clear color');
    assert(actual.visible>200 && actual.transparent>200);
    assert(actual.visible2/actual.visible>3.4 && actual.visible2/actual.visible<4.6,JSON.stringify(actual));
    console.log(JSON.stringify({gpuCapture:actual}));
  }

} finally {
  socket?.close();
  child.kill();
  await rm(profile,{force:true,recursive:true}).catch(()=>{});
}
