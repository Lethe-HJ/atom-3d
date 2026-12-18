// Exercise real Chromium IndexedDB across real Worker/page reloads, with HTTP cache disabled.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createServer} from 'node:http';
import {createReadStream} from 'node:fs';
import {mkdtemp, readFile, rm, stat} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join, resolve, sep} from 'node:path';
import {fileURLToPath} from 'node:url';
import {createHash} from 'node:crypto';

const executable = process.argv[2];
assert(executable, 'Supply Chrome or Chrome for Testing headless shell.');
const dist = resolve(process.argv[3] ?? fileURLToPath(new URL('../dist/', import.meta.url)));
const root = await mkdtemp(join(tmpdir(), 'atom3d-sample-cache-'));
const native = process.env.ATOM3D_NATIVE_CHROME === '1';
const paths = [];
const sample = '/samples/ethene.sdf';
const xyz = '/samples/ethene.xyz';
const large = '/samples/qa-multichunk.xyz';
const cancel = '/samples/qa-canceled.xyz';
const overflow = '/samples/qa-too-large.xyz';
const eviction = '/samples/qa-evict.xyz';
const pressure = '/samples/qa-cancel-under-pressure.xyz';
const real = '/atom-3d/sample-data/v1/qa-full-size.xyz';
const realFile = process.env.ATOM3D_IDB_LARGE_PATH;
const realSize = realFile ? (await stat(realFile)).size : 0;
const bytes = Buffer.alloc(6 * 1024 * 1024 + 103);
for (let i=0; i<bytes.length; i++) bytes[i]=(Math.imul(i,127)^(i>>>13))&255;
const digest = createHash('sha256').update(bytes).digest('hex');
let blocked = new Set();
const server = createServer(async (req, res) => {
  const path = new URL(req.url,'http://localhost').pathname;
  paths.push(path);
  if (blocked.has(path)) {
    res.writeHead(503).end();
    return;
  }
  if (path === '/samples/catalog.json' && realFile) {
    const list=JSON.parse(await readFile(join(dist,'samples','catalog.json'),'utf8'));
    list.push({title:'QA hosted 10M XYZ',url:real,file:'qa-full-size.xyz',kind:'xyz'});
    const body=Buffer.from(JSON.stringify(list));
    res.writeHead(200,{'Content-Length':body.length,'Content-Type':'application/json','Cache-Control':'no-store'}).end(body);
    return;
  }
  if (path === real && realFile) {
    res.writeHead(200, {'Content-Length':realSize, 'Content-Type':'application/octet-stream',
      'Cache-Control':'no-store'});
    const file=createReadStream(realFile);
    res.once('close',()=>file.destroy());
    file.on('error',()=>res.destroy());
    file.pipe(res);
    return;
  }
  if ([large, cancel, overflow, eviction, pressure].includes(path)) {
    res.writeHead(200, {'Content-Length':path === overflow ? 400*1024*1024 : bytes.length,
      'Content-Type':'application/octet-stream', 'Cache-Control':'no-store'});
    if (path === overflow) { res.flushHeaders(); return; }
    if (path === pressure && count(path) === 1) {
      res.write(bytes.subarray(0, 2 * 1024 * 1024));
      return; // intentionally leave the first download unfinished
    }
    res.end(bytes);
    return;
  }
  try {
    const file = resolve(dist, '.' + (path === '/' ? '/index.html' : path));
    if (!file.startsWith(dist + sep)) throw Error('outside test site');
    const body = await readFile(file);
    const ext = path.split('.').at(-1);
    const mime = ({js:'application/javascript',wasm:'application/wasm',json:'application/json',
      '/':'text/html',html:'text/html'})[ext] ?? 'application/octet-stream';
    res.writeHead(200, {'Content-Type':mime, 'Content-Length':body.length, 'Cache-Control':'no-store'});
    res.end(body);
  } catch {
    res.writeHead(404).end();
  }
});
server.listen(0,'127.0.0.1');
await once(server,'listening');
const url='http://127.0.0.1:'+server.address().port+'/';
const count=path=>paths.filter(x=>x===path).length;
const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms));
let chrome,socket;
try {
  const flags = [native?'--headless=new':'--headless','--enable-unsafe-webgpu','--no-first-run',
    '--disable-extensions','--remote-debugging-port=0','--user-data-dir='+join(root,'profile'),
    ...(!native ? ['--no-sandbox','--disable-dev-shm-usage','--use-angle=swiftshader','--enable-unsafe-swiftshader'] : []),
    'about:blank'];
  chrome=spawn(executable,flags,{stdio:['ignore','ignore','pipe']});
  const port=await new Promise((ok,bad)=>{
    let seen='';
    const timer=setTimeout(()=>bad(Error(seen||'CDP timeout')),15000);
    chrome.stderr.on('data',chunk=>{
      seen=(seen+chunk).slice(-12000);
      const p=seen.match(/DevTools listening on ws:\/\/[^:]+:(\d+)/);
      if(p){clearTimeout(timer);ok(p[1]);}
    });
    chrome.once('exit',()=>{clearTimeout(timer);bad(Error(seen));});
    chrome.once('error',bad);
  });
  const target=(await (await fetch('http://127.0.0.1:'+port+'/json/list')).json()).find(t=>t.type==='page');
  socket=new WebSocket(target.webSocketDebuggerUrl);
  await once(socket,'open');
  const pending=new Map();
  let seq=0;
  socket.addEventListener('message',event=>{
    const x=JSON.parse(event.data), entry=pending.get(x.id);
    if(!entry)return;
    pending.delete(x.id);
    if(x.error)entry.reject(Error(x.error.message));else entry.resolve(x.result);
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
  const poll=async (expression, timeout=10_000)=>{
    const until=Date.now()+timeout;
    while(Date.now()<until) { if(await js(expression))return;await sleep(40); }
    throw Error('Cache test timed out: '+expression+'; '+await js('document.querySelector("#status")?.textContent'));
  };
  const db = `new Promise((ok,bad)=>{const x=indexedDB.open('atom3d-hosted-samples-v1',1);
    x.onsuccess=()=>ok(x.result);x.onerror=()=>bad(x.error);})`;
  const entries = `async()=>{
    const d=await (${db});
    try{return await new Promise((ok,bad)=>{
      const x=d.transaction('entries').objectStore('entries').getAll();
      x.onsuccess=()=>ok(x.result);x.onerror=()=>bad(x.error);
    });} finally{d.close();}
  }`;
  await send('Network.enable');
  await send('Network.setCacheDisabled',{cacheDisabled:true});
  await send('Page.enable');
  const navigate=async()=>{
    await send('Page.navigate',{url});
    await poll('!!document.querySelector("#file") && !document.querySelector("#file").disabled');
  };
  const openMenu=async()=>{
    await js('document.querySelector("#sample-menu").showPopover()');
    await poll('!document.querySelector("#sample-select").disabled');
  };
  const openSample=async (label, name, expectedDouble=true, timeout)=>{
    await openMenu();
    await js(`(()=>{const s=document.querySelector('#sample-select');
      s.value=[...s.options].find(x=>x.textContent.includes(${JSON.stringify(label)})).value;
      s.dispatchEvent(new Event('change'));document.querySelector('#sample-open').click();})()`);
    await poll('document.querySelector("#structure").textContent.includes('+JSON.stringify(name)+')');
    await poll('document.querySelector("#scene").dataset.importState === "complete"',timeout);
    if(expectedDouble)await poll('document.querySelector("#scene").dataset.bondDouble === "1"');
  };
  const ethene=()=>openSample('乙烯 SDF','ethene.sdf');
  await navigate();
  assert.equal(count('/sample-fetch.js'),0);
  assert.equal(await js(`indexedDB.databases().then(x=>x.some(d=>d.name==='atom3d-hosted-samples-v1'))`),false);
  await openMenu();
  assert.equal(count(sample),0);
  assert.equal(count('/sample-fetch.js'),0);
  await ethene();
  assert.equal(count(sample),1);
  assert((await js(`(${entries})()`)).some(x=>!x.pending&&x.key.endsWith('ethene.sdf')));
  blocked.add(sample);
  await navigate();
  await ethene();
  assert.equal(count(sample),1,'reloaded Worker touched the sample server on hit');
  await openMenu();
  await js(`(()=>{const s=document.querySelector('#sample-select');
    s.value=[...s.options].find(x=>x.textContent.includes('乙烯 SDF')).value;
    s.dispatchEvent(new Event('change'));})()`);
  await send('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:root});
  await js('document.querySelector("#sample-download").click()');
  let saved;
  for(let i=0;i<100&&!saved;i++){
    try { saved=await readFile(join(root,'ethene.sdf')); } catch(e) { if(e.code!=='ENOENT')throw e; }
    if(!saved)await sleep(40);
  }
  assert(saved?.equals(await readFile(join(dist,'samples','ethene.sdf'))));
  assert.equal(count(sample),1,'cached download requested the sample server');

  const inspect=path=>js(`(async()=>{
    const {fetchSample}=await import('./sample-fetch.js');
    const r=await fetchSample(${JSON.stringify(path)}), data=await r.arrayBuffer();
    return {source:r.headers.get('X-Atom3d-Sample-Source'),size:data.byteLength,
      hash:[...new Uint8Array(await crypto.subtle.digest('SHA-256',data))]
        .map(x=>x.toString(16).padStart(2,'0')).join('')};
  })()`);
  assert.deepEqual(await inspect(large),{source:null,size:bytes.length,hash:digest});
  blocked.add(large);
  assert.deepEqual(await inspect(large),{source:'indexeddb',size:bytes.length,hash:digest});
  assert.equal(count(large),1);
  await openSample('乙烯 XYZ','ethene.xyz',false);
  assert.equal(count(xyz),1);
  blocked.add(xyz);
  await navigate();
  await openSample('乙烯 XYZ','ethene.xyz',false);
  assert.equal(count(xyz),1,'the byte-count XYZ reader did not publish its completed cache');
  await js(`(async()=>{const {fetchSample}=await import('./sample-fetch.js');
    const r=await fetchSample('${cancel}'), reader=r.body.getReader();
    await reader.read(); await reader.cancel();})()`);
  await poll(`(${entries})().then(rows=>!rows.some(x=>x.pending && x.target.endsWith('${cancel}')))`);
  assert(!(await js(`(${entries})()`)).some(x=>x.key.endsWith(cancel)));
  assert.deepEqual(await inspect(cancel),{source:null,size:bytes.length,hash:digest});
  assert.equal(count(cancel),2);

  // A network file outside the single-entry budget can still be streamed;
  // even its reservation must not exist. Cancel before the synthetic body.
  await js(`(async()=>{const {fetchSample}=await import('./sample-fetch.js');
    const r=await fetchSample('${overflow}'); await r.body.cancel();})()`);
  assert(!(await js(`(${entries})()`)).some(x=>x.key.endsWith(overflow)||x.target?.endsWith(overflow)));

  // Fill the budget with metadata padding, but prove hits for two genuine
  // multi-chunk records using their bytes and server request counts.
  const pressureMetadata=fill=>js(`(async()=>{const d=await (${db});
    await new Promise((ok,bad)=>{const t=d.transaction('entries','readwrite'), e=t.objectStore('entries');
      t.oncomplete=ok;t.onabort=()=>bad(t.error);
      const q=e.getAll();q.onsuccess=()=>{
        const oldest=q.result.find(x=>x.key.endsWith('${large}'));
        e.put({...oldest,used:0});
        if(${fill})e.put({key:'padding',generation:'padding',size:495*1024*1024,
          used:Date.now(),count:1,type:'application/octet-stream'});
      };
    });d.close();})()`);
  await pressureMetadata(true);
  const cacheBytes=rows=>rows.filter(x=>!x.pending).reduce((sum,x)=>sum+x.size,0);
  const cap=512*1024*1024;
  const beforePressure=cacheBytes(await js(`(${entries})()`));
  assert(beforePressure <= cap && beforePressure + bytes.length > cap);
  await js(`(async()=>{const {fetchSample}=await import('./sample-fetch.js');
    const r=await fetchSample('${pressure}');globalThis.stagedReader=r.body.getReader();
    await stagedReader.read();})()`);
  await poll(`(${entries})().then(rows=>rows.some(x=>x.pending && x.target.endsWith('${pressure}')))`);
  assert.equal(cacheBytes(await js(`(${entries})()`)),beforePressure,'reservation evicted a completed sample');
  await js('stagedReader.cancel()');
  await poll(`(${entries})().then(rows=>!rows.some(x=>x.pending && x.target.endsWith('${pressure}')))`);
  assert(!(await js(`(${entries})()`)).some(x=>x.key.endsWith(pressure)));
  blocked.add(cancel);
  for (const path of [large,cancel]) {
    assert.deepEqual(await inspect(path),{source:'indexeddb',size:bytes.length,hash:digest});
  }
  assert.equal(count(large),1);
  assert.equal(count(cancel),2);
  await pressureMetadata(false);
  assert.deepEqual(await inspect(pressure),{source:null,size:bytes.length,hash:digest});
  assert.equal(count(pressure),2);
  const promoted=await js(`(${entries})()`);
  assert(cacheBytes(promoted)<=cap && promoted.some(x=>x.key.endsWith(pressure)) &&
    promoted.some(x=>x.key.endsWith(cancel)) && !promoted.some(x=>x.key.endsWith(large)));

  // Age some synthetic metadata rather than allocating hundreds of MB to
  // verify the byte-budget eviction transaction.
  await js(`(async()=>{const d=await (${db});
    await new Promise((ok,bad)=>{const t=d.transaction('entries','readwrite'), e=t.objectStore('entries');
      t.oncomplete=ok;t.onabort=()=>bad(t.error);
      e.delete('padding');
      for(let i=0;i<3;i++) e.put({key:'old'+i,generation:'old'+i,size:190*1024*1024,used:i,count:1,type:'application/octet-stream'});
    });d.close();})()`);
  assert.deepEqual(await inspect(eviction),{source:null,size:bytes.length,hash:digest});
  const rows=await js(`(${entries})()`);
  assert(!rows.some(x=>x.key==='old0') && rows.some(x=>x.key==='old1'));
  await openMenu();
  const beforeClear=await js('document.querySelector("#structure").textContent');
  await js('document.querySelector("#sample-cache-clear").click()');
  await poll('document.querySelector("#sample-cache-status").textContent.includes("已清除")');
  assert.deepEqual(await js(`(${entries})()`),[]);
  assert.equal(await js('document.querySelector("#structure").textContent'),beforeClear);
  blocked.delete(sample);
  await ethene();
  assert.equal(count(sample),2,'cleared data did not miss and refill');
  const selected=await js(`(async()=>{const original=indexedDB.open;
    indexedDB.open=()=>{throw Error('storage blocked for test')};
    try {const {fetchSample}=await import('./sample-fetch.js?qa-unavailable');
         const r=await fetchSample('/samples/ethene.sdf');return (await r.blob()).size;}
    finally {indexedDB.open=original;}
  })()`);
  assert(selected>0);
  if (realFile) {
    const readLarge = async () => {
      const expected=String(process.env.ATOM3D_IDB_LARGE_ROWS ?? 10000000);
      await openSample('QA hosted 10M XYZ','qa-full-size.xyz',false,120_000);
      await poll('document.querySelector("#scene").dataset.importState === "complete" && '+
        'document.querySelector("#scene").dataset.importParsed === '+JSON.stringify(expected));
      const metrics = await js('({...document.querySelector("#scene").dataset})');
      assert(+metrics.importFirstPreviewMs > 0);
      if (+expected >= 10_000_000)
        assert(+metrics.importFirstPreviewMs < +metrics.importCompleteMs, JSON.stringify(metrics));
      return {firstMs:+metrics.importFirstPreviewMs,completeMs:+metrics.importCompleteMs,
        drawn:+metrics.importDrawn,readCalls:+metrics.importReadCalls};
    };
    await navigate();
    const cold=await readLarge();
    const complete = (await js(`(${entries})()`)).find(x=>!x.pending && x.key.endsWith(real));
    assert.equal(complete?.size,realSize);
    blocked.add(real);
    await navigate();
    const warm=await readLarge();
    assert.equal(count(real),1);
    console.log(JSON.stringify({hostedLarge:{bytes:realSize, cold,warm, fileRequests:count(real)}}));
  }
  console.log('IndexedDB: no startup open, first network then persistent Worker hit, saved download, chunk byte parity, cancellation under eviction pressure, size cap, LRU, clear, and storage-unavailable fallback passed.');
} finally {
  socket?.close();
  if(chrome && chrome.exitCode === null){
    chrome.kill();
    await Promise.race([once(chrome,'exit'),sleep(2500)]);
  }
  server.closeAllConnections();
  server.close();
  await rm(root,{recursive:true,force:true,maxRetries:5,retryDelay:120});
}
