// Controlled localhost cutover/fault rehearsal only; never points at the live site.
// Usage: node benchmarks/smoke_release_swap.mjs CHROME OLD_DIST NEW_DIST CHGCAR MODE
// See benchmarks/results/RELEASE-SWAP.md for build provenance and mode descriptions.
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtemp, readFile, writeFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {createServer} from 'node:http';
import {createHash} from 'node:crypto';
import {join, resolve, sep} from 'node:path';
import assert from 'node:assert/strict';
const [executable, a, b, density, arm] = process.argv.slice(2);
const legacyCif = arm === 'cif-legacy';
assert(['clean','race','candidate-missing','fixed-missing','cif-legacy'].includes(arm));
const missing=arm.endsWith('-missing');
const root=await mkdtemp(join(tmpdir(),'atom3d-rollout-'));
let active=missing||legacyCif?'B':'A', swapTriggered=false, breakGraph=missing;
const logs=[];
const prefix='/atom-3d/';
const roots={A:resolve(a),B:resolve(b)};
const server=createServer(async (req,res)=>{
  const path=new URL(req.url,'http://localhost').pathname;
  if (!path.startsWith(prefix)) {res.writeHead(404).end();return;}
  let generation=active;
  const file=path===prefix?'index.html':path.slice(prefix.length);
  const resolved=resolve(roots[generation], file);
  if(!resolved.startsWith(roots[generation]+sep)){res.writeHead(404).end();return;}
  try {
    if(breakGraph && file==='pkg/density.js') {logs.push({file,generation,code:404});res.writeHead(404).end();return;}
    const body=await readFile(resolved);
    // Simulate an old optional worker body already in-flight at the swap.
    if (arm==='race' && !swapTriggered && file==='density-worker.js') {
      assert.equal(generation,'A');
      active='B';swapTriggered=true;
    }
    const type=({js:'application/javascript',wasm:'application/wasm',html:'text/html',json:'application/json',css:'text/css'})[file.split('.').at(-1)]??'application/octet-stream';
    const tag='"'+createHash('sha256').update(body).digest('hex').slice(0,20)+'"';
    const code=req.headers['if-none-match']===tag?304:200;
    logs.push({file,generation,code,ifNoneMatch:!!req.headers['if-none-match']});
    res.writeHead(code,{'Content-Type':type,'Cache-Control':'no-cache','ETag':tag,...(code===200?{'Content-Length':body.length}:{})});
    res.end(code===200?body:undefined);
  } catch {
    logs.push({file,generation,code:404});
    res.writeHead(404).end();
  }
});
server.listen(0,'127.0.0.1');
await once(server,'listening');
const url='http://127.0.0.1:'+server.address().port+prefix;
const sleep=ms=>new Promise(ok=>setTimeout(ok,ms));
let chrome,socket;
try {
  chrome=spawn(executable,['--headless','--no-sandbox','--disable-dev-shm-usage','--use-angle=swiftshader','--enable-unsafe-swiftshader',
    '--enable-unsafe-webgpu','--no-first-run','--remote-debugging-port=0','--window-size=1440,900','--user-data-dir='+join(root,'profile'),'about:blank'],
    {stdio:['ignore','ignore','pipe']});
  const port=await new Promise((ok,bad)=>{
    let seen='';
    const t=setTimeout(()=>bad(Error(seen||'CDP start timeout')),15000);
    chrome.stderr.on('data',chunk=>{
      seen=(seen+chunk).slice(-10000);
      const p=seen.match(/DevTools listening on ws:\/\/[^:]+:(\d+)/);
      if(p){clearTimeout(t);ok(p[1]);}
    });
    chrome.once('error',bad);
    chrome.once('exit',()=>{clearTimeout(t);bad(Error(seen));});
  });
  const target=(await (await fetch('http://127.0.0.1:'+port+'/json/list')).json()).find(x=>x.type==='page');
  socket=new WebSocket(target.webSocketDebuggerUrl);
  await once(socket,'open');
  const pending=new Map();
  let seq=0;
  socket.addEventListener('message',event=>{
    const payload=JSON.parse(event.data), entry=pending.get(payload.id);
    if(!entry)return;
    pending.delete(payload.id);
    if(payload.error)entry.reject(Error(payload.error.message));else entry.resolve(payload.result);
  });
  const send=(method,params={})=>{
    const p=Promise.withResolvers(),id=++seq;
    pending.set(id,p);
    socket.send(JSON.stringify({id,method,params}));
    return p.promise;
  };
  const js=async expression=>{
    const r=await send('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true});
    if(r.exceptionDetails)throw Error(r.result.description ?? r.exceptionDetails.text);
    return r.result.value;
  };
  const el=id=>'document.getElementById('+JSON.stringify(id)+')';
  const state=key=>el('scene')+'.dataset.'+key;
  const poll=async (expression,timeout=12000)=>{
    const until=Date.now()+timeout;
    while(Date.now()<until){if(await js(expression))return;await sleep(50);}
    throw Error(expression+': '+JSON.stringify(await js('({status:'+el('status')+'?.textContent,density:'+el('density-status')+'?.textContent,metrics:{...'+el('scene')+'?.dataset}})')));
  };
  const choose=async (id,path)=>{
    const {root:doc}=await send('DOM.getDocument');
    const {nodeId}=await send('DOM.querySelector',{nodeId:doc.nodeId,selector:'#'+id});
    await send('DOM.setFileInputFiles',{nodeId,files:[path]});
  };
  const navigate=async()=>{
    await send('Page.navigate',{url});
    await poll('!!'+el('file')+' && !'+el('file')+'.disabled');
  };
  const pick=async()=>{
    await js('new Promise(ok=>requestAnimationFrame(()=>requestAnimationFrame(ok)))');
    const {x,y}=await js('(()=>{const r='+el('scene')+'.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})()');
    await send('Input.dispatchMouseEvent',{type:'mousePressed',x,y,button:'left',clickCount:1});
    await send('Input.dispatchMouseEvent',{type:'mouseReleased',x,y,button:'left',clickCount:1});
  };
  const selected=text=>el('selection')+'.textContent.includes('+JSON.stringify(text)+')';
  const exported=join(root,'rollout-edited.xyz');
  const exportText=async()=>{
    await rm(exported,{force:true});
    await js(el('edit-export')+'.click()');
    for(let i=0;i<100;i++) {
      try{return await readFile(exported,'utf8');}catch(e){if(e.code!=='ENOENT')throw e;}
      await sleep(50);
    }
    throw new Error('edited structure did not export');
  };
  const fixture=join(root,'rollout.xyz');
  await writeFile(fixture,'1\nrollout fixture\nAu 2.5 -3.125 1.25\n');
  await send('Page.enable');
  await send('Runtime.enable');
  await send('Page.addScriptToEvaluateOnNewDocument',{source:`(() => {
    window.releaseWorkerErrors=[];
    window.releaseConfirmations=[];
    window.confirm=text=>{window.releaseConfirmations.push(text);return true;};
    const NativeWorker=window.Worker;
    window.Worker=class extends NativeWorker {
      constructor(url,options) {
        super(url,options);
        this.addEventListener('error',e=>window.releaseWorkerErrors.push({url:String(url),type:e.constructor.name,message:e.message||''}));
      }
    };
  })()`});
  await send('Network.enable'); // Do not disable HTTP caching.
  await send('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:root});
  await navigate();
  await choose('file',fixture);
  await poll('!'+el('edit-controls')+'.disabled && '+el('structure')+'.textContent.includes("rollout.xyz")');
  await pick();
  await poll(selected('Au · (2.5000'));
  await js(el('editor')+'.open=true;'+el('edit-element')+'.value="Si";'+el('edit-position')+'.value="2.6 -3.125 1.25";'+el('edit-apply')+'.click()');
  await poll(selected('Si · (2.6000'));
  const expected='1\nrollout fixture\nSi 2.6e0 -3.125e0 1.25e0\n';
  assert(!logs.some(x=>x.file==='density-worker.js'),'density was not lazy');
  const checkEdits=async()=>{
    await poll(selected('Si · (2.6000')+' && !'+el('edit-undo')+'.disabled');
    assert.equal(await exportText(),expected);
    await js(el('edit-undo')+'.click()');
    await poll(selected('Au · (2.5000'));
    await js(el('edit-redo')+'.click()');
    await poll(selected('Si · (2.6000'));
    assert.equal(await exportText(),expected);
  };
  if (legacyCif) {
    const cif=join(root,'rollout.cif');
    await writeFile(cif,`data_rollout
_cell_length_a 5
_cell_length_b 5
_cell_length_c 5
_cell_angle_alpha 90
_cell_angle_beta 90
_cell_angle_gamma 90
_space_group_it_number 1
loop_
_atom_site_label
_atom_site_type_symbol
_atom_site_fract_x
_atom_site_fract_y
_atom_site_fract_z
Si1 Si .5 .5 .5
`);
    // Make the new shell load a real, fully available old Worker graph.
    const since=logs.length;
    active='A';
    await choose('file',cif);
    await poll(el('status')+'.textContent.includes("正在检查 CIF 模块")');
    assert.equal(await js(selected('Si · (2.6000')+' && !'+el('edit-undo')+'.disabled'),true);
    await poll(el('status')+'.textContent.includes("CIF 模块未响应")',10000);
    assert.deepEqual(await js('releaseWorkerErrors'),[]);
    assert.deepEqual(await js('releaseConfirmations'),[]);
    const legacy=logs.slice(since);
    for (const file of ['xyz-worker.js','snapshot-cache.js','pkg/structure.js']) {
      assert(legacy.some(x=>x.file===file&&x.generation==='A'&&[200,304].includes(x.code)),JSON.stringify(legacy));
    }
    assert(legacy.every(x=>x.code!==404));
    assert.equal(await readFile(fixture,'utf8'),'1\nrollout fixture\nAu 2.5 -3.125 1.25\n');
    await checkEdits();
    // Export clears dirty. Make the document dirty again to verify that
    // confirmation only happens once a matched Worker acknowledges the probe.
    await js(el('edit-undo')+'.click()');
    await poll(selected('Au · (2.5000'));
    await js(el('edit-redo')+'.click()');
    await poll(selected('Si · (2.6000'));
    // Switch back without reloading the tab and open exactly the same file.
    active='B';
    await choose('file',cif);
    await poll(state('importState')+' === "complete" && '+el('structure')+'.textContent.includes("rollout.cif")');
    assert.equal(await js('releaseConfirmations.length'),1);
    await pick();
    await poll(selected('Si1'));
    console.log(JSON.stringify({arm,legacy,dirtyEditsVerified:true,matchedRetryVerified:true}));
  } else {
  if(arm==='clean') {
    active='B';
    await checkEdits();
  }
  const start=logs.length;
  await choose('density-file',resolve(density));
  if(arm==='clean') await poll(state('densityState')+' === "ready"',18000);
  else if(arm==='fixed-missing') await poll(state('densityState')+' === "error"');
  else {
    await poll("releaseWorkerErrors.some(e=>e.url.includes('density-worker.js'))");
    await sleep(1000);
    assert.equal(await js(state('densityState')),'reading','the old tab did not get stuck on a module import failure');
  }
  const mixed=logs.slice(start);
  const current=await js('({status:'+el('status')+'.textContent,density:'+el('density-status')+'?.textContent,workerErrors:releaseWorkerErrors,confirmations:releaseConfirmations})');
  if(arm==='race') {
    assert(swapTriggered);
    assert(mixed.some(x=>x.file==='density-worker.js'&&x.generation==='A'));
    assert(mixed.some(x=>x.file==='pkg/atom3d.js'&&x.generation==='B'));
    // This kickoff suspends the old editable lease. On the old shell a
    // module-graph load error does not complete or restore the editor.
    const available=await js('!'+el('edit-controls')+'.disabled && !'+el('edit-undo')+'.disabled');
    assert(!available,'old tab unexpectedly recovered its dirty editable lease');
    current.editControlsAvailable=available;
  } else if(missing) {
    assert(current.confirmations.some(x=>x.includes('未导出的编辑')));
    assert(mixed.some(x=>x.file==='pkg/density.js'&&x.code===404));
    if(arm==='fixed-missing') {
      assert.match(current.density,/先导出当前结构/);
      await checkEdits();
      current.editControlsAvailable=true;
    } else {
      current.editControlsAvailable=await js('!'+el('edit-controls')+'.disabled && !'+el('edit-undo')+'.disabled');
      assert(!current.editControlsAvailable);
    }
    breakGraph=false;
  } else {
    assert(mixed.some(x=>x.file==='density-worker.js'&&x.generation==='B'));
    assert(mixed.some(x=>x.file==='pkg/density_bg.wasm'&&x.generation==='B'));
  }
  await navigate();
  await choose('file',fixture);
  await poll('!'+el('edit-controls')+'.disabled && '+el('structure')+'.textContent.includes("rollout.xyz")');
  await choose('density-file',resolve(density));
  await poll(state('densityState')+' === "ready"');
  console.log(JSON.stringify({arm,current,mixed,oldEditVerified:['clean','fixed-missing'].includes(arm),freshCandidateVerified:true}));
  }
} finally {
  socket?.close();
  if(chrome&&chrome.exitCode===null){chrome.kill();await Promise.race([once(chrome,'exit'),sleep(2500)]);}
  server.closeAllConnections();
  server.close();
  await rm(root,{recursive:true,force:true,maxRetries:5,retryDelay:100});
}
