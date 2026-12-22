// Native compositor oracle. Use PNG_DENSITY_FIXTURE=/path/to/Si/CHGCAR
// node benchmarks/smoke_png_native.mjs CHROME http://127.0.0.1:PORT/atom-3d/.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, rm, mkdir, readdir, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const [chrome, url] = process.argv.slice(2);
assert(chrome && new URL(url).hostname === '127.0.0.1');
const profile = await mkdtemp(join(tmpdir(), 'atom3d-png-'));
assert.equal(process.platform,'darwin','This check requires Apple Metal on macOS');
const child = spawn(chrome, [
  '--headless=new','--force-device-scale-factor=1','--force-color-profile=srgb',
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
  socket.onmessage=({data})=>{
    const msg=JSON.parse(data);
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
  await send('Runtime.enable');
  await send('Page.navigate',{url});
  const ready = '!!document.querySelector("#file") && !document.querySelector("#file").disabled';
  for(let i=0;i<100&&!await evaluate(ready);i++){
    await new Promise(r=>setTimeout(r,50));
  }
  assert.equal(await evaluate(ready),true);
  assert.match(await evaluate('document.querySelector("#structure").textContent'), /28/);
  const browser = (await (await fetch('http://127.0.0.1:'+port+'/json/version')).json()).webSocketDebuggerUrl;
  const bs = new WebSocket(browser);
  await once(bs,'open');
  const info = await new Promise((resolve,reject)=>{
    const timer=setTimeout(()=>reject(Error('SystemInfo timeout')),5000);
    bs.onmessage=e=>{const m=JSON.parse(e.data);if(m.id===1){clearTimeout(timer);resolve(m.result)}};
    bs.send(JSON.stringify({id:1,method:'SystemInfo.getInfo'}));
  });
  bs.close();
  const renderer=info.gpu.auxAttributes.glRenderer ?? '';
  const adapter=await evaluate("navigator.gpu.requestAdapter().then(x=>({vendor:x.info.vendor, architecture:x.info.architecture, fallback:x.info.isFallbackAdapter}))");
  console.log(JSON.stringify({renderer,adapter,webgpu:info.gpu.featureStatus.webgpu}));
  assert.match(renderer,/Apple.+Metal|Metal.+Apple/i);
  assert.equal(adapter.vendor.toLowerCase(),'apple');
  assert.equal(adapter.fallback,false);
  assert.equal(info.gpu.featureStatus.webgpu,'enabled');
  const wait=async (condition)=>{
    for(let i=0;i<200;i++){if(await evaluate(condition))return; await new Promise(r=>setTimeout(r,30));}
    throw Error(condition+' / '+await evaluate("document.querySelector('#png-status').textContent"));
  };
  await send('DOM.enable');
  await send('Emulation.setDeviceMetricsOverride',{width:1260,height:900,deviceScaleFactor:1,mobile:false});
  const fixture = process.env.PNG_DENSITY_FIXTURE;
  assert(fixture);
  const root = (await send('DOM.getDocument')).root.nodeId;
  const control=(await send('DOM.querySelector',{nodeId:root,selector:'#density-file'})).nodeId;
  await send('DOM.setFileInputFiles',{nodeId:control,files:[fixture]});
  const scene = 'document.querySelector("#scene")';
  const selection='document.querySelector("#selection").textContent';
  const density='document.querySelector("#density-visible")';
  await wait(scene+'.dataset.densityState==="ready" && +'+scene+'.dataset.densityTriangles>1000');
  const count=await evaluate(scene+'.dataset.densityTriangles');
  const width=process.env.PNG_ODD_WIDTH==='1'?769:768;
  await evaluate(scene+'.style.cssText="position:fixed;left:160px;top:120px;width:'+width+'px;height:620px;z-index:1000;outline:none;";if('+density+'.checked)'+density+'.click()');
  await wait(scene+'.width==='+width+' && '+scene+'.height===620');
  const settle=()=>evaluate('new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(()=>r(true))))');
  await settle();
  async function pick(x,y){
    await send('Input.dispatchMouseEvent',{type:'mousePressed',x,y,button:'left',clickCount:1});
    await send('Input.dispatchMouseEvent',{type:'mouseReleased',x,y,button:'left',clickCount:1});
    return await evaluate(selection);
  }
  const expected='原子 #1 · Si · (1.3672, 1.3672, 1.3672) Å';
  const hit=[498,476];
  assert.equal(await pick(...hit),expected);
  assert.equal(await evaluate(selection),expected);
  await evaluate(density+'.click(); if(!document.querySelector("#lattice-visible").checked)document.querySelector("#lattice-visible").click()');
  await settle();
  assert.equal(await evaluate(selection),expected);
  assert.equal(await evaluate(scene+'.getBoundingClientRect().toJSON().left'),160);
  assert.equal(await evaluate('devicePixelRatio'),1);
  const snap=async()=>{
    await settle();
    return (await send('Page.captureScreenshot',{format:'png',fromSurface:true,clip:{x:160,y:120,width,height:620,scale:1}})).data;
  };
  const live=await snap();
  const downloads=join(profile,'native-downloads');
  await mkdir(downloads);
  await send('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:downloads});
  await evaluate('document.querySelector("#png-menu").showPopover()');
  await wait('!document.querySelector("#png-prepare").disabled');
  await evaluate('document.querySelector("#png-scale").value="1";document.querySelector("#png-transparent").checked=false;document.querySelector("#png-prepare").click()');
  await wait('!document.querySelector("#png-save").disabled && document.querySelector("#png-status").textContent.includes("已准备")');
  await evaluate('document.querySelector("#png-save").click();document.querySelector("#png-menu").hidePopover()');
  let saveName;
  for(let i=0;i<125&&!saveName;i++){
    saveName=(await readdir(downloads)).find(x=>x.endsWith('.png'));
    if(!saveName) await new Promise(r=>setTimeout(r,30));
  }
  assert.equal(saveName,'atom-3d-'+width+'x620.png');
  const outfile=(await readFile(join(downloads,saveName))).toString('base64');
  assert.equal(await evaluate(selection),expected);
  const after=await snap();
  await evaluate(density+'.click()');
  const controlPng=await snap();
  assert.equal(await pick(...hit),expected);
  await evaluate(density+'.click()');
  const restored=await snap();
  const metrics=await evaluate('(async (inputs)=>{'+
    'const w='+width+',h=620,c=new OffscreenCanvas(w,h).getContext("2d",{willReadFrequently:true});'+
    'const arr=[];for(const png of inputs){const b=await createImageBitmap(await (await fetch("data:image/png;base64,"+png)).blob());if(b.width!==w||b.height!==h)throw Error("Bad shape");c.clearRect(0,0,w,h);c.drawImage(b,0,0);b.close();arr.push(c.getImageData(0,0,w,h).data);}'+
    'function compare(a,b){let bad=0,sum=0,max=0;for(let i=0;i<a.length;i+=4){const d=Math.max(Math.abs(a[i]-b[i]),Math.abs(a[i+1]-b[i+1]),Math.abs(a[i+2]-b[i+2]),Math.abs(a[i+3]-b[i+3]));if(d>3)bad++;sum+=d;max=Math.max(max,d);}return {bad,mean:sum/(w*h),max};}'+
    'return {export:compare(arr[0],arr[1]),after:compare(arr[0],arr[2]),densityOff:compare(arr[0],arr[3]),restore:compare(arr[0],arr[4]),background:Array.from(arr[0].slice(0,4))};})('+JSON.stringify([live,outfile,after,controlPng,restored])+')');
  console.log(JSON.stringify({densityTriangles:count,scene:width+'x620 DPR 1',hit,selection:expected,metrics}));
  assert(metrics.densityOff.bad>4000,'comparison does not detect density layer');
  assert(metrics.export.bad<100 && metrics.export.mean<0.25,'export and compositor did not match');
  assert(metrics.after.bad<100 && metrics.restore.bad<100,'live frame altered');

  await send('Emulation.setDeviceMetricsOverride',{width:2200,height:1280,deviceScaleFactor:1,mobile:false});
  await evaluate(scene+'.style.width="1920px";'+scene+'.style.height="1080px";');
  await wait(scene+'.width===1920 && '+scene+'.height===1080');
  await evaluate(`(()=>{window.pngEncoders=0;window.pngPayload=[]; const Base=window.Worker; window.Worker=class extends Base {
    constructor(url,...args){super(url,...args);this.isPng=String(url).endsWith('/image-export-worker.js');if(this.isPng)window.pngEncoders++;}
    postMessage(data,...args){if(this.isPng)window.pngPayload.push([data.width,data.height,data.samples]);return super.postMessage(data,...args);}
  }})()`);
  const openMenu = 'document.querySelector("#png-menu").showPopover()';
  const closeMenu = 'document.querySelector("#png-menu").hidePopover()';
  const optionValues = 'Array.from(document.querySelector("#png-scale").options,x=>x.value)';
  const start = 'document.querySelector("#png-prepare")';
  const checkOptions=async(w,h)=>wait('window.__atom3dPngOptions?.baseWidth==='+w+' && window.__atom3dPngOptions?.baseHeight==='+h+' && !'+start+'.disabled');
  await evaluate(openMenu);
  await checkOptions(1920,1080);
  assert.deepEqual(await evaluate(optionValues),['1','fit']);
  assert.match(await evaluate('document.querySelector("#png-scale").options[1].text'),/2816 × 1584/);
  // Simulate a queued request becoming stale before the accepted draw.
  await evaluate(scene+`.addEventListener('atom3d-image-capture',()=>{
    window.__atom3dPngProbeRequest.baseWidth--;
  },{once:true});`+start+'.click()');
  await wait('!'+start+'.disabled && document.querySelector("#png-status").textContent.includes("重新确认")');
  assert.equal(await evaluate('window.pngEncoders'),0);
  assert.deepEqual(await readdir(downloads),[saveName]);
  assert.equal(await evaluate(selection),expected);
  await evaluate(closeMenu);
  await evaluate(scene+'.style.width="1537px";'+scene+'.style.height="865px";');
  await wait(scene+'.width===1537 && '+scene+'.height===865');
  await evaluate(openMenu);
  await checkOptions(1537,865);
  assert.deepEqual(await evaluate(optionValues),['1']);
  // Same CSS box; only backing pixel ratio changes.
  await send('Emulation.setDeviceMetricsOverride',{width:2200,height:1280,deviceScaleFactor:2,mobile:false});
  try { await checkOptions(3074,1730); } catch(e) { console.log(await evaluate("JSON.stringify([devicePixelRatio,document.querySelector('#scene').width,document.querySelector('#scene').height,window.__atom3dPngOptions])"));throw e; }
  assert.deepEqual(await evaluate(optionValues),['fit']);
  assert.match(await evaluate('document.querySelector("#png-scale").options[0].text'),/缩小至.*1537 × 865/);
  assert.equal(await evaluate('window.__atom3dPngOptions.samples'),4);
  assert.equal(await evaluate(scene+'.getBoundingClientRect().width'),1537);
  await evaluate(start+'.click()');
  await wait('!document.querySelector("#png-save").disabled && document.querySelector("#png-status").textContent.includes("1537 × 865")');
  assert.deepEqual(await evaluate('window.pngPayload'),[[1537,865,4]]);
  await evaluate('document.querySelector("#png-save").click()');
  for (let i=0;i<125 && !(await readdir(downloads)).includes('atom-3d-1537x865.png');i++) await new Promise(r=>setTimeout(r,30));
  const file=await readFile(join(downloads,'atom-3d-1537x865.png'));
  assert.equal(file.readUInt32BE(16),1537);
  assert.equal(file.readUInt32BE(20),865);
  assert.equal(await evaluate(selection),expected);
  assert.deepEqual(await evaluate('['+scene+'.width,'+scene+'.height]'),[3074,1730]);
  console.log('PNG preflight: 16:9 fallback, stale rejection without encoder, coprime DPR1, DPR2 below-current fallback with 4 samples and retained selection.');
} finally {
  socket?.close();
  child.kill();
  await rm(profile,{force:true,recursive:true}).catch(()=>{});
}
