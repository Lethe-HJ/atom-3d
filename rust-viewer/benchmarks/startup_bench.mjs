#!/usr/bin/env node
// Usage: node startup_bench.mjs chrome dist [candidate-dist] . See README.
import { createServer } from 'node:http';
import { spawn } from 'node:child_process';
import { readdir, readFile, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { resolve, join, extname } from 'node:path';
import { once } from 'node:events';
import { gzipSync } from 'node:zlib';
import { tmpdir } from 'node:os';
import assert from 'node:assert/strict';
const [chrome, ...dirs] = process.argv.slice(2);
assert(chrome && dirs.length && dirs.length <= 2, 'Provide Chrome and one/two dist directories');
const cfg = {
  runs: +process.env.ATOM3D_STARTUP_RUNS || 3,
  idleMs: +process.env.ATOM3D_STARTUP_IDLE_MS || 750,
  network: (process.env.ATOM3D_STARTUP_NETWORK || 'normal,slow').split(','),
  native: process.env.ATOM3D_NATIVE_CHROME === '1',
  actions: process.env.ATOM3D_STARTUP_ACTIONS === '1',
  densityFile: process.env.ATOM3D_STARTUP_DENSITY_FILE || null,
  forbidIdle: process.env.ATOM3D_STARTUP_FORBID_IDLE || null,
  assertSplit: process.env.ATOM3D_STARTUP_ASSERT_SPLIT === '1',
  gzip: process.env.ATOM3D_STARTUP_GZIP !== '0',
  packagedGzip: process.env.ATOM3D_STARTUP_PACKAGED_GZIP === '1',
};
const MIME = {'.html':'text/html; charset=utf-8','.css':'text/css; charset=utf-8','.js':'application/javascript','.mjs':'application/javascript','.json':'application/json','.wasm':'application/wasm','.xyz':'text/plain; charset=utf-8','.extxyz':'text/plain; charset=utf-8','.svg':'image/svg+xml'};
const delays = {
  normal:null,
  slow:{ offline:false,latency:150,downloadThroughput:1600000/8,uploadThroughput:750000/8,connectionType:'cellular3g' },
};
const sleep = n => new Promise(ok => setTimeout(ok,n));
const round = x => x == null ? null : +x.toFixed(1);
function stats(ns) {
  ns = ns.filter(n=>n!=null).sort((a,b)=>a-b);
  const center = Math.floor(ns.length / 2);
  return ns.length ? {median:round(ns.length % 2 ? ns[center] : (ns[center - 1] + ns[center]) / 2), min:round(ns[0]), max:round(ns.at(-1)), values:ns.map(round)} : null;
}
function initMark() {
  const log = globalThis.__atom3dStart = { first: null, submissions: 0, canvas: null, pipelines: [] };
  if (!globalThis.GPUQueue) return;
  const devices = new WeakMap(), textures = new WeakMap(), views = new WeakMap(), passes = new WeakMap(), buffers = new WeakMap();
  function wrap(type,key, decorate) {
    const original = type.prototype[key];
    type.prototype[key] = function(...args) {return decorate(this, original, args);};
  }
  for(const key of ['createRenderPipeline','createRenderPipelineAsync']) {
    if(typeof GPUDevice.prototype[key]!=='function') continue;
    wrap(GPUDevice,key,(self,fn,args)=>{
      const pipeline=Reflect.apply(fn,self,args);
      const desc=args[0];
      log.pipelines.push({label:desc?.label ?? '', samples:desc?.multisample?.count ?? 1,
        method:key, at:performance.now()});
      return pipeline;
    });
  }
  wrap(GPUCanvasContext,'configure',(self,fn,args)=>{
    const result=Reflect.apply(fn,self,args);
    devices.set(self,args[0].device);
    return result;
  });
  wrap(GPUCanvasContext,'getCurrentTexture',(self,fn,args)=>{
    const texture=Reflect.apply(fn,self,args);
    if(self.canvas?.id==='scene') textures.set(texture,{canvas:self.canvas,device:devices.get(self)});
    return texture;
  });
  wrap(GPUTexture,'createView',(self,fn,args)=>{
    const view=Reflect.apply(fn,self,args);
    const info=textures.get(self);
    if(info) views.set(view,info);
    return view;
  });
  wrap(GPUCommandEncoder,'beginRenderPass',(self,fn,args)=>{
    const pass=Reflect.apply(fn,self,args);
    const attachments=args[0].colorAttachments ?? [];
    const match=Array.from(attachments).flatMap(a=>[a?.resolveTarget,a?.view]).map(v=>views.get(v)).find(Boolean);
    if(match) passes.set(self,match);
    return pass;
  });
  wrap(GPUCommandEncoder,'finish',(self,fn,args)=>{
    const buffer=Reflect.apply(fn,self,args);
    const info=passes.get(self);
    if(info) buffers.set(buffer,info);
    return buffer;
  });
  wrap(GPUQueue,'submit',(self,fn,args)=>{
    const result=Reflect.apply(fn,self,args);
    const hit=Array.from(args[0]).map(b=>buffers.get(b)).find(x=>x && x.device?.queue===self);
    if(hit) {
      log.submissions++;
      if(log.first===null) {
        log.first=performance.now();
        log.canvas=[hit.canvas.width,hit.canvas.height];
      }
    }
    return result;
  });
}
async function assets(dir) {
  const files=new Map();
  async function walk(sub='') {
    for(const item of await readdir(join(dir,sub),{withFileTypes:true})) {
      const relative=sub+item.name;
      if(item.isDirectory()) { await walk(relative+'/'); continue; }
      if(!item.isFile()) continue;
      const type=MIME[extname(relative)] || 'application/octet-stream';
      const raw=await readFile(join(dir,relative));
      const gz=cfg.gzip && MIME[extname(relative)] ? gzipSync(raw,{level:6}) : null;
      files.set('/atom-3d/'+relative,{raw,type,gz:gz && gz.length < raw.length ? gz : null});
    }
  }
  await walk();
  if(cfg.gzip && cfg.packagedGzip){
    for(const [key,info] of files){
      const packaged=files.get(key+'.gz');
      if(packaged && packaged.raw.length<info.raw.length) info.gz=packaged.raw;
    }
  }
  return files;
}
async function runTrial({mount,network,run}) {
  const profile=await mkdtemp(join(tmpdir(),'atom3d-startup-chrome-'));
  const flags=[
    '--headless=new',...(!cfg.native?['--no-sandbox','--disable-dev-shm-usage','--use-angle=swiftshader','--enable-unsafe-swiftshader']:[]),
    '--no-first-run','--no-default-browser-check','--remote-debugging-port=0',
    '--disable-background-networking','--disable-component-update','--force-device-scale-factor=1',
    '--window-size=1440,900','--user-data-dir='+profile,'--enable-unsafe-webgpu','about:blank',
  ];
  const http=[], cdp=[], errors=[], attached=new Map();
  const sideTasks=new Set();
  const cname={page:'page'};
  let socket,child,origin,seq=0,tab,phase='startup',startup;
  const actionTiming={}, actionPipelines={};
  let actionStart;
  const beginAction=name=>{phase=name;actionStart=process.hrtime.bigint();};
  const endAction=()=>{actionTiming[phase]=round(Number(process.hrtime.bigint()-actionStart)/1e6);};
  const pending=new Map();
  const server=createServer((req,res)=>{
    const path=new URL(req.url,'http://localhost').pathname;
    const obj=mount.get(path==='/atom-3d/'?'/atom-3d/index.html':path);
    if(!obj || !['GET','HEAD'].includes(req.method)) {
      http.push({phase,path,method:req.method,status:404,bodyBytes:0,rawBytes:0});
      res.writeHead(404,{'Content-Length':0,'Cache-Control':'no-store'}).end();
      return;
    }
    const useGzip=obj.gz && /\bgzip\b/.test(req.headers['accept-encoding'] ?? '');
    const body=useGzip?obj.gz:obj.raw;
    const headers={'Content-Type':obj.type,'Content-Length':body.length,'Cache-Control':'no-store',Vary:'Accept-Encoding'};
    if(useGzip)headers['Content-Encoding']='gzip';
    http.push({phase,path,method:req.method,status:200,bodyBytes:req.method==='HEAD'?0:body.length,rawBytes:req.method==='HEAD'?0:obj.raw.length,encoding:headers['Content-Encoding'] ?? 'identity'});
    res.writeHead(200,headers).end(req.method==='HEAD'?undefined:body);
  });
  try {
    server.listen(0,'127.0.0.1');
    await once(server,'listening');
    origin='http://127.0.0.1:'+server.address().port;
    child=spawn(chrome,flags,{stdio:['ignore','ignore','pipe']});
    const browserWS=await new Promise((ok,bad)=>{
      let log='';
      const t=setTimeout(()=>bad(Error('Chrome did not start: '+log)),12000);
      child.stderr.on('data',x=>{
        log=(log+String(x)).slice(-12000);
        const found=log.match(/DevTools listening on (ws:\/\/[^\s]+)/);
        if(found){clearTimeout(t);ok(found[1]);}
      });
      child.once('error',e=>{clearTimeout(t);bad(e);});
      child.once('exit',()=>{clearTimeout(t);bad(Error(log));});
    });
    socket=new WebSocket(browserWS);
    await once(socket,'open');
    const send=(method,params={},sessionId)=>{
      const id=++seq,f=Promise.withResolvers();
      const timer=setTimeout(()=>{pending.delete(id);f.reject(Error('CDP timeout: '+method));},15000);
      pending.set(id,{...f,timer});
      socket.send(JSON.stringify(sessionId?{id,method,params,sessionId}:{id,method,params}));
      return f.promise;
    };
    function bg(task) {
      sideTasks.add(task);
      task.catch(e=>errors.push(String(e))).finally(()=>sideTasks.delete(task));
    }
    const auto={autoAttach:true,waitForDebuggerOnStart:true,flatten:true};
    async function net(sessionId) {
      await send('Network.enable',{},sessionId);
      await send('Network.setCacheDisabled',{cacheDisabled:true},sessionId);
      if(delays[network]) await send('Network.emulateNetworkConditions',delays[network],sessionId);
    }
    socket.addEventListener('message', e=>{
      const msg=JSON.parse(e.data);
      const waiter=pending.get(msg.id);
      if(waiter) {
        pending.delete(msg.id);clearTimeout(waiter.timer);
        if(msg.error)waiter.reject(Error(msg.error.message));else waiter.resolve(msg.result);
        return;
      }
      const p=msg.params;
      const session=msg.sessionId ?? 'browser';
      if(msg.method==='Target.attachedToTarget' && p.targetInfo.type!=='page') {
        cname[p.sessionId]=p.targetInfo.type;
        bg((async()=>{
          try{await net(p.sessionId);await send('Target.setAutoAttach',auto,p.sessionId);}
          finally{if(p.waitingForDebugger)await send('Runtime.runIfWaitingForDebugger',{},p.sessionId);}
        })());
      } else if(msg.method==='Network.requestWillBeSent' && p.request.url.startsWith(origin + '/')) {
        const record={phase,type:cname[session] ?? 'page',path:p.request.url.slice(origin.length),method:p.request.method,when:p.wallTime,wireBytes:null};
        cdp.push(record);attached.set(session+':'+p.requestId,record);
      } else if(msg.method==='Network.loadingFinished') {
        const record=attached.get(session+':'+p.requestId);
        if(record)record.wireBytes=p.encodedDataLength;
      } else if(msg.method==='Network.loadingFailed') {
        const record=attached.get(session+':'+p.requestId);
        if(record)record.error=p.errorText;
      } else if(msg.method==='Runtime.exceptionThrown') {
        errors.push(p.exceptionDetails?.exception?.description ?? p.exceptionDetails?.text);
      }
    });
    const targets=await send('Target.getTargets');
    const targetId=targets.targetInfos.find(x=>x.type==='page').targetId;
    ({sessionId:tab}=await send('Target.attachToTarget',{targetId,flatten:true}));
    cname[tab]='page';
    await send('Page.enable',{},tab);
    await send('Runtime.enable',{},tab);
    await net(tab);
    await send('Target.setAutoAttach',auto,tab);
    await send('Emulation.setDeviceMetricsOverride',{width:1440,height:900,deviceScaleFactor:1,mobile:false},tab);
    await send('Page.addScriptToEvaluateOnNewDocument',{source:'('+initMark.toString()+')()'},tab);
    const js=async expression=>{
      const a=await send('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true},tab);
      if(a.exceptionDetails)throw Error(a.exceptionDetails.exception?.description ?? 'evaluate failed');
      return a.result.value;
    };
    const poll=async (script,max=12000)=>{
      const end=Date.now()+max;
      while(Date.now()<end){const a=await js(script);if(a)return a;await sleep(25);}
      throw Error('Timeout: '+script+' '+JSON.stringify(await js('({state:document.readyState,status:document.querySelector("#status")?.textContent,log:window.__atom3dStart})')));
    };
    await send('Page.navigate',{url:origin+'/atom-3d/'},tab);
    await poll('window.__atom3dStart?.first != null && document.querySelector("#structure")?.textContent?.includes("28")');
    await poll('document.readyState==="complete"');
    await sleep(cfg.idleMs);
    startup=await js(`(() => {
      const n=performance.getEntriesByType("navigation")[0];
      const p=Object.fromEntries(performance.getEntriesByType("paint").map(t=>[t.name,t.startTime]));
      return {fp:p["first-paint"]??null,fcp:p["first-contentful-paint"]??null,dcl:n.domContentLoadedEventEnd,
        firstSubmit:window.__atom3dStart.first,canvas:window.__atom3dStart.canvas,dpr:devicePixelRatio,
        title:document.querySelector("#structure")?.textContent,ua:navigator.userAgent,
        pipelines:window.__atom3dStart.pipelines};
    })()`);
    assert(startup.firstSubmit>=0 && startup.canvas.every(n=>n>0));
    if(cfg.actions) {
      beginAction('sample-menu');
      await js('document.querySelector(\'button[popovertarget="sample-menu"]:not([popovertargetaction])\').click()');
      await poll('document.querySelector("#sample-select")?.options.length>=21');
      endAction();
      const chooseFile=async(selector,fixture)=>{
        const doc=(await send('DOM.getDocument',{},tab)).root;
        const {nodeId}=await send('DOM.querySelector',{nodeId:doc.nodeId,selector},tab);
        await send('DOM.setFileInputFiles',{nodeId,files:[fixture]},tab);
      };
      beginAction('hosted-static-sample');
      await js(`(() => {
        const select=document.querySelector("#sample-select");
        const i=Array.from(select.options).findIndex(x=>/乙烯|ethene/i.test(x.textContent));
        select.selectedIndex=i>=1?i:2;
        select.dispatchEvent(new Event("change", {bubbles:true}));
        document.querySelector("#sample-open").click();
      })()`);
      await poll('document.querySelector("#scene")?.dataset.importState==="complete" && document.querySelector("#structure")?.textContent?.includes("ethene")',30000);
      endAction();
      // Explicit SDF topology is displayed by default when selected.
      // Its first live bond draw should compile a single needed pipeline.
      await poll('+document.querySelector("#scene")?.dataset.bondCount>0');
      await poll('window.__atom3dStart.pipelines.some(p=>p.label.includes("indexed bond"))');
      actionPipelines.hostedStatic=await js('window.__atom3dStart.pipelines');
      assert(http.some(x=>x.phase===phase && x.path.endsWith('/ethene.sdf')),'observed real hosted sample request');
      assert(cdp.some(x=>x.phase===phase && x.type==='worker' && x.path.endsWith('/ethene.sdf')),'positive control: saw dedicated Worker fetch the sample');
      await js('document.querySelector("#sample-menu")?.hidePopover()');
      await js('if(document.querySelector("#bonds").checked)document.querySelector("#bonds").click()');
      beginAction('local-xyz');
      const fixture=join(profile,'headless-fixture.xyz');
      await writeFile(fixture,'1\nstartup fixture\nAu 2.5 -3.125 1.25\n');
      await chooseFile('#file',fixture);
      await poll('document.querySelector("#scene")?.dataset.importState==="complete" && document.querySelector("#structure")?.textContent?.includes("headless-fixture")',30000);
      endAction();
      beginAction('local-trajectory');
      const trj=join(profile,'headless-trajectory.xyz');
      await writeFile(trj,'2\nf1\nC 0 0 0\nO 1 0 0\n2\nf2\nC 0 0 0\nO 1.1 0 0\n');
      await chooseFile('#trajectory-file',trj);
      await poll('document.querySelector("#scene")?.dataset.trajectoryState==="ready" && document.querySelector("#scene")?.dataset.trajectoryFrame==="0"',30000);
      endAction();
      if(cfg.densityFile) {
        beginAction('local-density');
        actionPipelines.beforeDensity=await js('window.__atom3dStart.pipelines');
        await chooseFile('#density-file',resolve(cfg.densityFile));
        await poll('document.querySelector("#scene")?.dataset.densityState==="ready" && +document.querySelector("#scene")?.dataset.densityTriangles>1000',40000);
        await poll('window.__atom3dStart.pipelines.some(p=>p.label.includes("shell color"))');
        actionPipelines.localDensity=await js('window.__atom3dStart.pipelines');
        endAction();
      }
      await sleep(350);
    }
    await Promise.allSettled([...sideTasks]);
    if(errors.length) console.error('trace warnings:',errors);
    const startupRequests=http.filter(x=>x.phase==='startup');
    if(cfg.forbidIdle) assert(!startupRequests.some(x=>new RegExp(cfg.forbidIdle).test(x.path)),
      'lazy-only resource appeared during the startup idle window: '+JSON.stringify(startupRequests));
    if(cfg.assertSplit) {
      const critical=['/atom-3d/','/atom-3d/pkg/atom3d.js','/atom-3d/pkg/atom3d_bg.wasm'];
      if(mount.get('/atom-3d/index.html').raw.includes('href="./viewer.css"'))
        critical.push('/atom-3d/viewer.css');
      assert.deepEqual(startupRequests.filter(q=>q.status===200).map(q=>q.path).sort(),critical,
        'startup fetched outside the required shell/render assets or duplicated a preload');
      assert.deepEqual(startup.pipelines.map(x=>[x.label,x.samples]),[['atoms',1],['cell',1]],
        'startup created shaders for an optional visualization');
      if(cfg.actions){
        assert.deepEqual(actionPipelines.hostedStatic.slice(startup.pipelines.length).map(x=>[x.label,x.samples]),
          [['indexed bond impostors',1]], 'first actual explicit bond draw should only create its 1× pipeline');
        if(cfg.densityFile) assert(!actionPipelines.beforeDensity.some(p=>p.label.includes('shell')),'density pipeline created before local density');
        const paths=name=>http.filter(x=>x.phase===name && x.status===200).map(x=>x.path);
        assert.deepEqual(paths('sample-menu'),['/atom-3d/samples/catalog.json']);
        assert(paths('hosted-static-sample').some(x=>x.endsWith('/sample-fetch.js')));
        for(const [stage,module] of [['local-xyz','structure'],['local-trajectory','trajectory'],...(cfg.densityFile?[['local-density','density']]:[])]) {
          const requested=paths(stage);
          assert(requested.some(s=>s.endsWith('/pkg/'+module+'_bg.wasm')),stage+' missing own WASM');
          assert(!requested.some(s=>s.endsWith('/pkg/atom3d_bg.wasm')),stage+' refetched renderer WASM');
          assert(!requested.some(s=>s.endsWith('/sample-fetch.js')),stage+' fetched the hosted sample helper');
          assert(requested.filter(s=>s.endsWith('.wasm')).length===1,stage+' requested more than one WASM');
        }
      }
    }
    const bytes=startupRequests.reduce((n,x)=>n+x.bodyBytes,0);
    const raw=startupRequests.reduce((n,x)=>n+x.rawBytes,0);
    const wire=cdp.filter(x=>x.phase==='startup').reduce((n,x)=>n+(x.wireBytes??0),0);
    return {network,run,...startup,actionTiming,actionPipelines,pipelineCount:startup.pipelines.length,requests:startupRequests.length,blobs:startupRequests.filter(x=>x.status===200).length,bodyBytes:bytes,rawBytes:raw,cdpWireBytes:wire,server:http,networkTrace:cdp,traceWarnings:errors};
  } finally {
    if(socket)socket.close();
    for(const waiter of pending.values())clearTimeout(waiter.timer);
    server.closeAllConnections();
    server.close();
    if(child && child.exitCode===null && child.signalCode===null){
      child.kill();
      await Promise.race([once(child,'exit'),sleep(1500)]);
      child.kill('SIGKILL');
    }
    await rm(profile,{recursive:true,force:true});
  }
}
const versions=[];
for(const d of dirs) versions.push({dir:resolve(d),mount:await assets(resolve(d)),trials:[]});
for(const network of cfg.network){
  assert(network in delays,'network must be normal or slow');
  for(let run=0;run<cfg.runs;run++){
    const order=run%2===0?versions:[...versions].reverse();
    for(const item of order) {
      const outcome=await runTrial({mount:item.mount,network,run});
      item.trials.push(outcome);
      console.error(JSON.stringify({dir:item.dir,network,run,fcp:round(outcome.fcp),firstSubmit:round(outcome.firstSubmit),reqs:outcome.requests,bytes:outcome.bodyBytes}));
    }
  }
}
const data={config:cfg,throttle:delays.slow,results:versions.map(({dir,trials})=>({
  dir,trials,summary:Object.fromEntries(cfg.network.map(n=>[n,Object.fromEntries(['fp','fcp','dcl','firstSubmit','pipelineCount','requests','blobs','bodyBytes','rawBytes','cdpWireBytes'].map(k=>[k,stats(trials.filter(r=>r.network===n).map(x=>x[k]))]))]))
}))};
if(process.env.ATOM3D_STARTUP_RESULTS) await writeFile(process.env.ATOM3D_STARTUP_RESULTS,JSON.stringify(data,null,2)+'\n');
console.log(JSON.stringify({config:cfg,throttle:delays.slow,results:data.results.map(({dir,summary,trials})=>({dir,summary,firstStartupRequests:trials[0].server.filter(x=>x.phase==='startup'),firstStartupPipelines:trials[0].pipelines}))},null,2));
