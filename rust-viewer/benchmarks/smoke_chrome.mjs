import {displayStyleProbe,verifyDisplayStyles} from './smoke_display_styles.mjs';
// Isolated Chrome/WebGPU smoke with real file picker input via DevTools.
// Usage: node benchmarks/smoke_chrome.mjs /path/to/chrome-headless-shell [10M.xyz]
// ATOM3D_LATTICE=1 adds crystal inspection, hide/show and anisotropic supercell checks.
// ATOM3D_WORKBENCH_UI=1 checks real workbench controls; ATOM3D_UI_MOBILE=1 uses a narrow viewport.
// Optional ATOM3D_UI_SCREENSHOTS is an existing local directory; SwiftShader may present a blank canvas in CDP captures.
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { createReadStream } from 'node:fs';
import {createHash} from 'node:crypto';
import {verifyQuartz2x2} from './quartz_oracle.mjs';
import { createInterface } from 'node:readline';
import { mkdtemp, readFile, writeFile, readdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';
import { macEnvironment, startRssSampler } from './baseline_metrics.mjs';

const executable = process.argv[2];
assert(executable, 'Supply a Chrome or Chrome for Testing headless binary.');
const fullFile = process.argv[3] && resolve(process.argv[3]);
const expectedRows = String(process.env.ATOM3D_EXPECTED_ROWS || '10000000');
assert(/^\d+$/.test(expectedRows));
const root = await mkdtemp(join(tmpdir(), 'atom3d-chrome-'));
const sleep = ms => new Promise(ok => setTimeout(ok, ms));
const serverCode = 'from http.server import ThreadingHTTPServer,SimpleHTTPRequestHandler\n' +
  's=ThreadingHTTPServer(("127.0.0.1",0),SimpleHTTPRequestHandler)\n' +
  'print(s.server_port,flush=True)\ns.serve_forever()';
const remoteUrl = process.env.ATOM3D_TEST_URL;
const dist = process.env.ATOM3D_TEST_DIST
  ? resolve(process.env.ATOM3D_TEST_DIST)
  : fileURLToPath(new URL('../dist/', import.meta.url));
const native = process.env.ATOM3D_NATIVE_CHROME === '1';
// Automation must never activate a test window on the user's desktop.
const surfaceMode = native ? 'native-headless' : 'swiftshader-headless';
const server = remoteUrl ? null : spawn('python3', ['-u', '-c', serverCode],
  { cwd: dist, stdio: ['ignore', 'pipe', 'ignore'] });
const baselineOutput = process.env.ATOM3D_BASELINE_RESULT;
if (baselineOutput) {
  assert(native && process.platform === 'darwin', 'Baseline requires native Chrome on macOS.');
  assert(process.env.ATOM3D_SOURCE_SHA && process.env.ATOM3D_ARTIFACT_SHA && process.env.ATOM3D_FIXTURE_SHA);
}
let chrome, socket, stopRss, densityVisual = null, trajectoryBenchmark = null;
const densityTimings = [];
const processRss = {};
const services = [];
try {
  const [port] = server ? await Promise.race([once(server.stdout, 'data'), once(server, 'exit').then(() => {
    throw new Error('HTTP server did not start'); })]) : [];
  const url = remoteUrl || ('http://127.0.0.1:' + String(port).trim() + '/');
  const origin = new URL(url).origin;
  const flags = [
    native ? '--headless=new' : '--headless',
    ...(!native ? ['--no-sandbox', '--disable-dev-shm-usage', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'] : ['--force-device-scale-factor=1']),
    '--no-first-run', '--remote-debugging-port=0',
    native ? '--window-size=1920,1080' : '--window-size=1280,800',
    '--user-data-dir=' + join(root, 'profile'), '--enable-unsafe-webgpu',
    'about:blank',
  ];
  chrome = spawn(executable, flags, { stdio: ['ignore', 'ignore', 'pipe'] });
  const cdp = await new Promise((ok, bad) => {
    let output = '';
    const timer = setTimeout(() => bad(new Error(output || 'CDP start timeout')), 15000);
    chrome.stderr.on('data', chunk => {
      if (process.env.ATOM3D_DEBUG_CHROME) process.stderr.write(chunk);
      output = (output + String(chunk)).slice(-16000);
      const m = output.match(/DevTools listening on ws:\/\/[^:]+:(\d+)/);
      if (m) { clearTimeout(timer); ok(m[1]); }
    });
    chrome.once('error', bad);
    chrome.once('exit', () => { clearTimeout(timer); bad(new Error(output)); });
  });
  const targets = await (await fetch('http://127.0.0.1:' + cdp + '/json/list')).json();
  socket = new WebSocket(targets.find(x => x.type === 'page').webSocketDebuggerUrl);
  await once(socket, 'open');
  let seq = 0;
  const pending = new Map();
  const unexpected = [];
  socket.addEventListener('message', event => {
    const msg = JSON.parse(event.data);
    if (msg.id && pending.has(msg.id)) {
      const f = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) f.reject(new Error(msg.error.message)); else f.resolve(msg.result);
    } else if (msg.method === 'Runtime.exceptionThrown') {
      unexpected.push(msg.params.exceptionDetails.text);
    } else if (msg.method === 'Network.requestWillBeSent') {
      const url = msg.params.request.url;
      if (url.startsWith('http')) services.push(url);
    }
  });
  const send = (method, params = {}) => {
    const id = ++seq;
    const f = Promise.withResolvers();
    pending.set(id, f);
    socket.send(JSON.stringify({ id, method, params }));
    return f.promise;
  };
  const js = async expression => {
    const response = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
    if (response.exceptionDetails) throw new Error(expression + ': ' + (response.result.description ?? response.exceptionDetails.exception?.description ?? response.exceptionDetails.text));
    return response.result.value;
  };
  const poll = async (expression, timeout = 15000) => {
    const until = Date.now() + timeout;
    while (Date.now() < until) {
      if (await js(expression)) return;
      await sleep(50);
    }
    throw new Error('Timed out: ' + expression + ' ; ' +
      JSON.stringify(await js('({status:document.querySelector("#status")?.textContent,metrics:{...document.querySelector("#scene")?.dataset}})')));
  };
  const choose = async (path, selector = "#file") => {
    const { root: doc } = await send('DOM.getDocument');
    const { nodeId } = await send('DOM.querySelector', { nodeId: doc.nodeId, selector });
    await send('DOM.setFileInputFiles', { nodeId, files: [path] });
  };
  const canvas = 'document.querySelector("#scene")';
  const state = key => canvas + '.dataset.' + key;
  const metrics = () => js('({...'+ canvas + '.dataset})');

  await send('Page.enable');
  await send('Runtime.enable');
  await send('Network.enable');
  const beginRss = () => { if (baselineOutput) stopRss = startRssSampler(chrome.pid); };
  const finishRss = async name => {
    if (stopRss) {
      processRss[name] = await stopRss();
      assert(processRss[name].samples.length, 'no Chrome RSS samples');
      stopRss = undefined;
    }
  };
  const realTrajectory = process.env.ATOM3D_REAL_TRAJECTORY;
  let probeSource;
  if (realTrajectory) {
    const probe = () => {
      const OriginalWorker = window.Worker;
      window.trajectoryProbe = { requests: [], ready: [], index: [], errors: [], opening: 0 };
      window.Worker = class extends OriginalWorker {
        constructor(path, options) {
          if (!String(path).endsWith('/trajectory-worker.js')) { super(path, options); return; }
          const functionBody = (url => {
            let memory;
            for (const method of ['instantiate', 'instantiateStreaming']) {
              const original = WebAssembly[method].bind(WebAssembly);
              WebAssembly[method] = async (...args) => {
                const result = await original(...args);
                memory ??= (result.instance ?? result).exports.memory;
                return result;
              };
            }
            const originalPost = self.postMessage.bind(self);
            self.postMessage = (message, ...rest) =>
              originalPost({ ...message, wasmBytes: memory?.buffer.byteLength ?? 0 }, ...rest);
            const early = [];
            const queue = event => early.push(event.data);
            self.addEventListener('message', queue);
            import(url).then(() => {
              self.removeEventListener('message', queue);
              for (const data of early) self.dispatchEvent(new MessageEvent('message', {data}));
            }).catch(error => originalPost({kind:'error', error:String(error)}));
          }).toString();
          const url = new URL(path, location.href).href;
          const boot = URL.createObjectURL(new Blob(['(' + functionBody + ')(' + JSON.stringify(url) + ')'],
            {type:'text/javascript'}));
          super(boot, options);
          this.isTrajectory = true;
          this.blobUrl = boot;
          this.frames = new Map();
          this.addEventListener('message', ({data}) => {
            const p = window.trajectoryProbe, now = performance.now();
            URL.revokeObjectURL(this.blobUrl);
            if (data.kind === 'index') p.index.push({...data, now});
            if (data.kind.includes('error')) p.errors.push({...data, now});
            if (data.kind === 'frame') this.frames.set(data.generation, {now, cacheHit:data.cacheHit, bufferedSource:data.bufferedSource});
            if (data.kind !== 'snapshot') return;
            const generation = data.generation;
            setTimeout(() => {
              const c = document.querySelector('#scene');
              if (c?.dataset.trajectoryState !== 'ready' ||
                  Number(c.dataset.trajectoryFrame) !== data.frame ||
                  !this.frames.has(generation) || p.ready.some(row => row.generation === generation)) return;
              const request = p.requests.find(r => r.generation === generation);
              if (!request) return;
              const metadata = this.frames.get(generation);
              p.ready.push({frame:data.frame, generation, now:performance.now(), started:request.now,
                metadata:metadata.now, cacheHit:metadata.cacheHit, bufferedSource:metadata.bufferedSource, wasmBytes: data.wasmBytes});
              this.frames.delete(generation);
            });
          });
        }
        postMessage(message, ...args) {
          if (this.isTrajectory) {
            const p = window.trajectoryProbe, now = performance.now();
            if (message.kind === 'open') p.opening = now;
            if (message.kind === 'seek') p.requests.push({frame:message.frame,generation:message.generation,now});
          }
          return super.postMessage(message, ...args);
        }
        terminate() {
          if (this.blobUrl) URL.revokeObjectURL(this.blobUrl);
          return super.terminate();
        }
      };
    };
    probeSource = '(' + probe.toString() + ')()';
  }
  const uploadChunks = process.env.ATOM3D_ATOM_UPLOAD_CHUNKS === '1';
  if (uploadChunks) {
    await send('Page.addScriptToEvaluateOnNewDocument', {source: `(() => {
      const label = 'shared atom vertex and bond position buffer';
      const writes = window.atomUploadWrites = [];
      const draws = window.atomUploadDraws = [];
      const buffers = new WeakMap();
      const bound = new WeakMap();
      const write = GPUQueue.prototype.writeBuffer;
      const set = GPURenderPassEncoder.prototype.setVertexBuffer;
      const draw = GPURenderPassEncoder.prototype.draw;
      let next = 0;
      const identity = buffer => {
        if (!buffers.has(buffer)) buffers.set(buffer, ++next);
        return buffers.get(buffer);
      };
      GPUQueue.prototype.writeBuffer = function (buffer, offset, data, start=0, length) {
        if (buffer.label === label) {
          const elementBytes = data.BYTES_PER_ELEMENT ?? 1;
          const bytes = length === undefined ? data.byteLength-start*elementBytes : length*elementBytes;
          writes.push([identity(buffer), offset, bytes, buffer.size]);
        }
        return write.apply(this, arguments);
      };
      GPURenderPassEncoder.prototype.setVertexBuffer = function (slot, buffer) {
        if (slot === 0) bound.set(this, buffer?.label === label ? identity(buffer) : 0);
        return set.apply(this, arguments);
      };
      GPURenderPassEncoder.prototype.draw = function (vertices, instances, firstVertex=0, firstInstance=0) {
        const id = bound.get(this);
        if (id) draws.push([id,vertices,instances,firstInstance]);
        return draw.apply(this, arguments);
      };
    })()`});
  }
  const atomSize = process.env.ATOM3D_ATOM_SIZE === '1';
  if (atomSize) {
    await send('Page.addScriptToEvaluateOnNewDocument', {source: `(() => {
      const write=GPUQueue.prototype.writeBuffer;
      GPUQueue.prototype.writeBuffer=function(buffer, offset, data, ...rest) {
        if(buffer.label==='camera' && offset===0) {
          const v=ArrayBuffer.isView(data)?new DataView(data.buffer,data.byteOffset,data.byteLength):new DataView(data);
          window.visualSize={sphere:v.getFloat32(128,true),bond:v.getFloat32(136,true),projectionX:v.getFloat32(64,true)};
        }
        return write.call(this,buffer,offset,data,...rest);
      };
    })()`});
  }
  const styleTest=process.env.ATOM3D_DISPLAY_STYLES==='1';
  if(styleTest) await send('Page.addScriptToEvaluateOnNewDocument',{source:displayStyleProbe});
  await send('Page.navigate', { url });
  await poll('document.querySelector("#file") && !document.querySelector("#file").disabled');
  if (probeSource) await js(probeSource);
  assert.match(await js('document.querySelector("#structure").textContent'), /28/);
  if (atomSize) {
    const fixture=join(root,'display-size.xyz');
    await writeFile(fixture,'1\nDisplay radius\nC 0 0 0\n');
    await choose(fixture);
    await poll(state('importDrawn')+' === "1" && window.visualSize?.sphere > 0');
    const first=await js('visualSize');
    assert(Math.abs(first.sphere-.042)<1e-6);
    const el=id=>'document.getElementById('+JSON.stringify(id)+')';
    const point=await js(`(() => {
      const r=${canvas}.getBoundingClientRect();
      return {x:r.x+r.width/2+1.5*visualSize.sphere*visualSize.projectionX*r.width/2,y:r.y+r.height/2};
    })()`);
    const pick=async()=>{
      await send('Input.dispatchMouseEvent',{type:'mousePressed',...point,button:'left',clickCount:1});
      await send('Input.dispatchMouseEvent',{type:'mouseReleased',...point,button:'left',clickCount:1});
    };
    const selection=el('selection')+'.textContent';
    const change=async percent=>{
      await js(el('atom-size')+'.value="'+percent+'";'+el('atom-size')+'.dispatchEvent(new Event("input",{bubbles:true}));');
      await poll('Math.abs(visualSize.sphere-'+first.sphere*percent/100+')<1e-6');
      assert.equal(await js(el('atom-size-readout')+'.textContent'),percent+'%');
      assert.equal(await js('visualSize.bond'),first.bond);
    };
    await pick();
    assert.match(await js(selection),/未选中/);
    await change(200);
    await pick();
    await poll(selection+'.includes("C · (0.0000, 0.0000, 0.0000)")');
    await change(50);
    await pick();
    await poll(selection+'.includes("未选中")');
    assert.equal(await readFile(fixture,'utf8'),'1\nDisplay radius\nC 0 0 0\n');
    await change(100);
    console.log('Atom display size: rendered uniform and offset picking agree; bonds and source coordinates unchanged.');
  }
  if(styleTest) await verifyDisplayStyles({js,poll,send,choose,metrics,state,canvas,root,dist});
  if (process.env.ATOM3D_CIF === '1') {
    const fixtures = fileURLToPath(new URL('../tests/fixtures/', import.meta.url));
    const summary = 'document.querySelector("#structure").textContent';
    const details = 'document.querySelector("#selection").textContent';
    const waitForCif = async (count, text) => {
      await poll(state("importState") + ' === "complete" && ' + state("importDrawn") +
        ' === "' + count + '" && ' + state("importFirstPreviewMs") + ' && ' + summary + '.includes(' + JSON.stringify(text) + ')');
      assert((await metrics()).importFirstPreviewMs);
    };
    assert.match(await js('document.querySelector("#file").accept'), /\.cif/);
    for (const [path, count, check] of [
      [process.env.ATOM3D_CIF_SN_IN, 6, '应用 48 条文件操作'],
      [process.env.ATOM3D_CIF_QUARTZ, 9, '特殊位点近重合'],
    ]) {
      if (!path) continue;
      await choose(resolve(path));
      await waitForCif(count,check);
    }
    const shifted = join(fixtures,'cif-shifted-inversion.cif');
    await choose(shifted);
    await waitForCif(1,'应用 2 条文件操作');
    const atCenter = async () => {
      const pt = await js('(()=>{let r=' + canvas + '.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})()');
      await send('Input.dispatchMouseEvent', {type:'mousePressed', ...pt, button:'left',clickCount:1});
      await send('Input.dispatchMouseEvent', {type:'mouseReleased', ...pt, button:'left',clickCount:1});
    };

    const mixed = join(root,'mixed.cif');
    const base = await readFile(shifted,'utf8');
    await writeFile(mixed, base.replace('_space_group_IT_number 2','_space_group_IT_number 1').replace("\n'1/2-x,-y,-z'", '').replace('C1 C 0.25 0 0 1', 'Sn1 Sn .5 .5 .5 0.9\nIn1 In .5 .5 .5 0.0672'));
    await choose(mixed);
    await waitForCif(2,'2 个源位点');
    await atCenter();
    await poll(details+'.includes("同坐标占位") && '+details+'.includes("0.0672") && '+details+'.includes("0.9") && '+details+'.includes("分数 (0.500000, 0.500000, 0.500000)")');
    const invalid = join(root,'broken.cif');
    await writeFile(invalid,base.replace('C1 C 0.25 0 0 1','C1 C 0.25 0 0'));
    await choose(invalid);
    await poll(state("importState") + ' === "error"');
    assert.match(await js(summary), /mixed\.cif/);
    await atCenter();
    await poll(details+'.includes("同坐标占位") && '+details+'.includes("0.0672")');
    if (process.env.ATOM3D_CIF_EDIT === '1') {
      const byId = id => 'document.getElementById('+ JSON.stringify(id) + ')';
      const button = id => js(byId(id)+'.click()');
      const enabled = id => '!' + byId(id) + '.disabled && !' + byId(id) + '.closest("fieldset").disabled';
      const status = t => byId('cif-status')+'.textContent.includes('+JSON.stringify(t)+')';
      // The preceding broken-file attempt restored the mixed document.
      await js(byId('lattice-panel')+'.open=true;window.confirm=()=>true;');
      await poll('!'+byId('cif-controls')+'.hidden && '+enabled('cif-apply'));
      const original = await readFile(mixed);
      const sentinel=join(root,'existing-output.cif');
      await writeFile(sentinel,'sentinel: must not change\n');
      await js(byId('cif-a')+'.value="8";'+byId('cif-keep-cart')+'.checked=true;');
      await button('cif-apply');
      await poll(status('晶胞视图已更新')+' && '+enabled('cif-undo'));
      assert.match(await js(summary),/派生 P 1/);
      await poll(details+'.includes("0.0672")');
      await button('cif-undo');
      await poll(status('晶胞视图已更新')+' && '+enabled('cif-redo'));
      assert.match(await js(summary),/恒等操作|应用 1 条/);
      await button('cif-redo');
      await poll(status('晶胞视图已更新')+' && '+enabled('cif-undo'));
      await js(byId('cif-na')+'.value="2";'+byId('cif-nb')+'.value="2";');
      await button('cif-repeat');
      await poll(state('importDeclared')+' === "8" && '+enabled('cif-prepare'));
      assert.match(await js(summary),/2×2×1 虚拟超胞/);
      await button('cif-prepare');
      await poll(enabled('cif-save')+' && '+status('可下载为新文件'));
      // Changing the repeat grid must invalidate the previously ready Blob.
      await js(byId('cif-na')+'.value="3";');
      await button('cif-repeat');
      await poll(state('importDeclared')+' === "12" && '+enabled('cif-prepare')+' && '+byId('cif-save')+'.disabled');
      assert(!(await readdir(root)).some(x=>x.startsWith('atom-3d-derived-')));
      await button('cif-prepare');
      await poll(enabled('cif-save'));
      await send('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:root});
      await button('cif-save');
      let saved;
      for(let i=0;i<120 && !saved;i++) {
        const name=(await readdir(root)).find(x=>/^atom-3d-derived-r.*\.cif$/.test(x));
        if(name) saved=join(root,name);
        else await new Promise(ok=>setTimeout(ok,50));
      }
      assert(saved,'derived CIF did not download');
      const payload=await readFile(saved,'utf8');
      assert.match(payload,/_space_group_IT_number 1/);
      assert.deepEqual(await readFile(mixed),original);
      assert.equal(await readFile(sentinel,"utf8"),"sentinel: must not change\n");
      await choose(saved);
      await poll(state('importDeclared')+' === "12" && '+enabled('cif-apply')+' && '+summary+'.includes("atom-3d-derived-")');
      assert.match(await js(summary),/文件声明 P 1/);
      if(process.env.ATOM3D_CIF_SN_IN) {
        const real=resolve(process.env.ATOM3D_CIF_SN_IN);
        const untouched=await readFile(real);
        await choose(real);
        await poll(state('importDeclared')+' === "6" && '+enabled('cif-prepare'));
        await button('cif-prepare');
        const fileHasBonds=/^\s*_geom_bond[_\.]/im.test(untouched.toString('utf8'));
        await poll(status(fileHasBonds ? '无法保留这些键' : '包含无序组')+' && '+byId('cif-save')+'.disabled');
        assert.deepEqual(await readFile(real),untouched);
      }
      console.log('CIF editor: apply/undo/redo, retained selection, virtual repeats, stale save invalidation, new-file download/reopen, and disorder refusal passed.');
    }
    if (process.env.ATOM3D_CIF_DRAFT === '1') {
      const byId = id => 'document.getElementById('+JSON.stringify(id)+')';
      const click = id => js(byId(id)+'.click()');
      const draftStatus = text => byId('new-cell-status')+'.textContent.includes('+JSON.stringify(text)+')';
      const original = await js(summary);
      await js(byId('open-menu')+'.showPopover();');
      await click('new-cell-open');
      await poll(byId('new-cell-dialog')+'.open');
      await js(byId('new-cell-sites')+'.value="Si 1 0 0";');
      await click('new-cell-create');
      await poll(draftStatus('分数坐标')+' && '+byId('new-cell-dialog')+'.open');
      assert.equal(await js(summary),original);
      await click('new-cell-cancel');
      await poll('!'+byId('new-cell-dialog')+'.open');
      assert.equal(await js(summary),original);

      await js(byId('open-menu')+'.showPopover();window.draftConfirms=[];window.confirm=x=>{draftConfirms.push(x);return true;};');
      await click('new-cell-open');
      await js(byId('new-cell-a')+'.value="4";'+byId('new-cell-b')+'.value="5";'+
        byId('new-cell-c')+'.value="6";'+byId('new-cell-gamma')+'.value="120";'+
        byId('new-cell-sites')+'.value='+JSON.stringify("Si4+ .125 .25 .5\nO2- .5 .5 .5\nCa .25 .25 .25 0")+';');
      await click('new-cell-create');
      await poll('!'+byId('new-cell-dialog')+'.open && '+summary+'.includes("新建晶胞.cif") && '+state('importDrawn')+' === "2"');
      assert.match(await js(summary),/文件声明 P 1/);
      assert(Math.abs(Number(await js(byId('cif-gamma')+'.value'))-120)<1e-9);
      await js(byId('lattice-panel')+'.open=true;');
      await click('cif-prepare');
      await poll('!'+byId('cif-save')+'.disabled');
      await send('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:root});
      const namesBefore = new Set(await readdir(root));
      await click('cif-save');
      let saved;
      for (let i=0;i<100&&!saved;i++) {
        const name=(await readdir(root)).find(x=>/^atom-3d-derived-r.*\.cif$/.test(x)&&!namesBefore.has(x));
        if(name) saved=join(root,name);
        else await new Promise(ok=>setTimeout(ok,50));
      }
      assert(saved,'draft did not produce a new file');
      const payload=await readFile(saved,'utf8');
      assert.match(payload,/Si1 Si4\+/);
      assert.match(payload,/O2 O2-/);
      assert.match(payload,/Ca3 Ca.* 0e0/);
      await js('window.confirm=x=>{draftConfirms.push(x);return false;};');
      const confirmations = await js('draftConfirms.length');
      await choose(saved);
      await poll('draftConfirms.length === '+(confirmations+1));
      assert.match(await js(summary),/新建晶胞.cif/);
      await js('window.confirm=()=>true;');
      await choose(saved);
      await poll(summary+'.includes("atom-3d-derived-") && '+state('importDrawn')+' === "2"');
      console.log('New P1 draft: invalid input and cancel preserved the prior scene, authored sites exported/reopened, unsaved draft guarded.');
    }
    if (process.env.ATOM3D_QUARTZ_EXPORT) {
      const sourcePath=resolve(process.env.ATOM3D_QUARTZ_EXPORT);
      const source=await readFile(sourcePath);
      assert.equal(createHash('sha256').update(source).digest('hex'),'6eefcfba00c5cfe57099af00a9c525e114f796a170ed420b59e1760f4a1d7e3f');
      const basename=sourcePath.split(/[/\\]/).at(-1);
      const byId=id=>'document.getElementById('+JSON.stringify(id)+')';
      await js('window.confirm=()=>true;'+byId('lattice-panel')+'.open=true;');
      await choose(sourcePath);
      await poll(summary+'.includes('+JSON.stringify(basename)+') && '+state('importDrawn')+' === "9" && !'+byId('cif-cell-form')+'.disabled');
      await js(byId('cif-na')+'.value="2";'+byId('cif-nb')+'.value="2";'+byId('cif-repeat')+'.click()');
      await poll(state('importDeclared')+' === "36" && !'+byId('cif-prepare')+'.disabled');
      await js(byId('cif-prepare')+'.click()');
      await poll('!'+byId('cif-save')+'.disabled');
      await send('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:root});
      const namesBefore=new Set(await readdir(root));
      await js(byId('cif-save')+'.click()');
      let output;
      for(let i=0;i<100&&!output;i++) {
        const name=(await readdir(root)).find(f=>/^atom-3d-derived-.*\.cif$/.test(f)&&!namesBefore.has(f));
        if(name) output=join(root,name);
        else await new Promise(r=>setTimeout(r,50));
      }
      assert(output);
      const volume=verifyQuartz2x2(await readFile(output,'utf8'));
      assert.deepEqual(await readFile(sourcePath),source);
      await choose(output);
      await poll(summary+'.includes("atom-3d-derived-") && '+state('importDeclared')+' === "36" && '+state('importDrawn')+' === "36"');
      assert.match(await js(summary),/文件声明 P 1/);
      console.log('Pinned COD 1011172: 36 sites match an independent orbit; '+volume.toFixed(6)+' Å³, original unchanged.');
    }
    console.log('CIF: picker, lattice preview, source coordinates, coincident occupancy and rollback passed.');
    await js('document.querySelector("#demo").click()');
    await poll(summary+'.includes("LiFePO")');
  }
  if (process.env.ATOM3D_WORKBENCH_UI === '1') {
    const screenshotDir = process.env.ATOM3D_UI_SCREENSHOTS;
    const screenshot = async name => {
      if (!screenshotDir) return;
      await sleep(650); // Allow resize, WebGPU submit and compositing before capture.
      const { data } = await send('Page.captureScreenshot', { format: 'png' });
      await writeFile(join(screenshotDir, name + '.png'), Buffer.from(data, 'base64'));
    };
    const click = async selector => {
      const rect = await js(`(() => {
        const node = document.querySelector(${JSON.stringify(selector)});
        const {x,y,width,height} = node.getBoundingClientRect();
        const target = document.elementFromPoint(x + width / 2, y + height / 2);
        if (!width || !height || !target || !node.contains(target)) throw Error('not clickable: ' + node.outerHTML);
        return {x:x+width/2,y:y+height/2};
      })()`);
      await send('Input.dispatchMouseEvent', { type: 'mousePressed', button: 'left', clickCount: 1, ...rect });
      await send('Input.dispatchMouseEvent', { type: 'mouseReleased', button: 'left', clickCount: 1, ...rect });
    };
    const mobile = process.env.ATOM3D_UI_MOBILE === '1';
    const viewport = mobile ? { width: 390, height: 844 } : { width: 1440, height: 900 };
    await send('Emulation.setDeviceMetricsOverride', { ...viewport, deviceScaleFactor: 1, mobile: false });
    await poll(`innerWidth === ${viewport.width} && ${canvas}.width > 300`);
    const widths = await js('({scroll:document.documentElement.scrollWidth,client:document.documentElement.clientWidth})');
    assert.equal(widths.scroll, widths.client, 'horizontal overflow: ' + JSON.stringify(widths));
    if (!mobile) {
      assert((await js(canvas + '.getBoundingClientRect().width / innerWidth')) > .75);
      assert((await js(canvas + '.getBoundingClientRect().height / innerHeight')) > .8);
    }
    await screenshot(mobile ? 'mobile' : 'desktop');

    await click('button[popovertarget="sample-menu"]:not([popovertargetaction])');
    await poll('document.querySelector("#sample-menu").matches(":popover-open")');
    await poll('!document.querySelector("#sample-select").disabled');
    const count = await js('document.querySelector("#sample-select").options.length - 1');
    assert(count >= 21, 'test structure catalog disappeared');
    assert.equal(await js('document.querySelector("#sample-open").disabled'), true);
    const fetchesBeforeChoice = services.length;
    await js(`(() => {
      const s = document.querySelector('#sample-select');
      s.selectedIndex = 1;
      s.dispatchEvent(new Event('change', { bubbles: true }));
    })()`);
    await poll('!document.querySelector("#sample-download").hidden && !document.querySelector("#sample-open").disabled');
    assert.equal(services.length, fetchesBeforeChoice, 'choosing an entry must not start a download');
    await screenshot(mobile ? 'mobile-samples' : 'desktop-samples');
    await click('#demo');
    await poll('!document.querySelector("#sample-menu").matches(":popover-open")');
    await click('button[popovertarget="open-menu"]');
    await poll('document.querySelector("#open-menu").matches(":popover-open")');
    assert.equal(await js('document.querySelector("#trajectory-file").disabled'), false);
    await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
    await poll('!document.querySelector("#open-menu").matches(":popover-open")');
    await click('#reset');

    if (!mobile) {
      const start = await js(canvas + '.getBoundingClientRect().width');
      await click('.inspector-heading');
      await poll('!document.querySelector("#inspector").open');
      assert((await js(canvas + '.getBoundingClientRect().width')) > start + 175);
      await click('.inspector-heading');
      await poll('document.querySelector("#inspector").open');
      await click('#fps-switch');
      await poll('!document.querySelector("#fps-hud").hidden');
      await click('#fps-switch');
      await poll('document.querySelector("#fps-hud").hidden');
      assert.equal(await js('document.querySelector("#editor").open'), false);
      await click('#editor summary');
      await poll('document.querySelector("#editor").open');
      assert.equal(await js('document.documentElement.scrollHeight === innerHeight'), true, 'the desktop inspector should scroll independently');

    }

    const drop = async (files, expectPreview = true) => {
      const result = await js(`(() => {
        const canvas = document.querySelector('#scene'), dataTransfer = new DataTransfer();
        for (const name of ${JSON.stringify(files)}) {
          dataTransfer.items.add(new File(['1\\nWorkbench drop\\nC 0 0 0\\n'], name));
        }
        const cancels = type => !canvas.dispatchEvent(new DragEvent(type, { dataTransfer, bubbles: true, cancelable: true }));
        const dragAccepted = cancels('dragover');
        const hover = canvas.hasAttribute('data-file-hover');
        const dropAccepted = cancels('drop');
        const cleared = !canvas.hasAttribute('data-file-hover');
        return [dragAccepted, hover, dropAccepted, cleared];
      })()`);
      assert.deepEqual(result, expectPreview ? [true,true,true,true] : [false,false,false,true]);
    };
    await drop(['structure.cif']);
    await poll('document.querySelector("#status").textContent.includes("这里接受")');
    await drop(['first.xyz', 'second.xyz']);
    await poll('document.querySelector("#status").textContent.includes("一次拖入一个")');
    await drop(['workbench.xyz']);
    await poll(state('importState') + ' === "complete" && ' + state('importParsed') + ' === "1"');
    assert.match(await js('document.querySelector("#structure").textContent'), /workbench\.xyz/);
    if (!mobile && screenshotDir) {
      await screenshot('desktop-editor');
    }
    if (screenshotDir && process.env.ATOM3D_DENSITY_FILE) {
      await choose(resolve(process.env.ATOM3D_DENSITY_FILE), '#density-file');
      await poll(state('densityState') + ' === "ready"');
      await js('document.querySelector("#density-panel").open = true; document.querySelector("#editor").open = false');
      await screenshot('desktop-density');
    }
    assert(services.every(x => x.startsWith(origin + '/')), 'unexpected off-origin request');
    assert.equal(unexpected.length, 0, unexpected.join('\n'));
    console.log(JSON.stringify({ workbenchUi: 'passed', viewport, samples: count }));
  }
  const adapterInfo = "(async()=>{const a=await navigator.gpu.requestAdapter();return a&&{vendor:a.info.vendor,architecture:a.info.architecture,description:a.info.description,device:a.info.device,fallback:a.info.isFallbackAdapter}})()";
  let adapter;
  for (let i = 0; i < 10 && !adapter; i++) {
    adapter = await js(adapterInfo);
    if (!adapter) await sleep(50);
  }
  assert(adapter, 'No WebGPU adapter available');
  if (native) assert.equal(adapter.fallback, false, 'selected a fallback adapter');
  console.log(JSON.stringify({ adapter, surfaceMode }));

  if (realTrajectory) {
    beginRss();
    const expected = Number(process.env.ATOM3D_TRAJECTORY_FRAMES || 201);
    const original = process.env.ATOM3D_ORIGINAL_TRAJECTORY;
    if (original) {
      await choose(resolve(original), '#trajectory-file');
      await poll('trajectoryProbe.errors.some(x => x.kind === "seek-error")', 30000);
      const failure = await js('trajectoryProbe.errors[0].error');
      assert.match(failure, /Atoms\.|invalid metadata key/);
      console.log(JSON.stringify({ originalQuippyRejected: failure }));
      await send('Page.reload', {ignoreCache:false});
      await poll('document.querySelector("#trajectory-file") && !document.querySelector("#trajectory-file").disabled && !window.trajectoryProbe');
      await js(probeSource);
    }
    const rss = () => {
      const rows = execFileSync('ps', ['-axo', 'pid=,ppid=,rss='], {encoding:'utf8'}).trim().split('\n')
        .map(line => line.trim().split(/\s+/).map(Number));
      const all = new Set([chrome.pid]);
      for (let changed = true; changed;) {
        changed = false;
        for (const [pid, parent] of rows) if (all.has(parent) && !all.has(pid)) { all.add(pid); changed = true; }
      }
      return rows.filter(row => all.has(row[0])).reduce((sum, row) => sum + row[2], 0);
    };
    const sample = (count, offset) => Array.from({length:count}, (_, index) => (index * 77 + offset) % expected);
    const collect = async (frame, gen) => {
      await js('(()=>{const slider=document.querySelector("#trajectory-slider");slider.value=' + frame +
        ';slider.dispatchEvent(new Event("input",{bubbles:true}));return true})()');
      try { await poll('trajectoryProbe.ready.some(x=>x.generation===' + gen + ') || trajectoryProbe.errors.length'); }
      catch (e) { console.error(JSON.stringify({seekFailure:frame, generation:gen, last:await js('trajectoryProbe.ready.slice(-4)')})); throw e; }
      const packet = await js('trajectoryProbe.ready.find(x=>x.generation===' + gen + ')');
      assert(packet, JSON.stringify(await js('trajectoryProbe.errors')));
      assert.equal(packet.frame,frame);
      return packet;
    };
    const quantile = values => {
      const v = [...values].sort((a,b)=>a-b);
      return {n:v.length,p50:v[Math.ceil(v.length*.5)-1],p95:v[Math.ceil(v.length*.95)-1],max:v.at(-1)};
    };
    const whole = [rss()];
    await choose(resolve(realTrajectory), '#trajectory-file');
    await poll('trajectoryProbe.ready.length && trajectoryProbe.index.some(x=>x.done) || trajectoryProbe.errors.length', 60000);
    assert.deepEqual(await js('trajectoryProbe.errors'), []);
    const initial = await js('({open:trajectoryProbe.opening, index:trajectoryProbe.index.find(x=>x.done), ready:trajectoryProbe.ready[0]})');
    assert.equal(initial.index.frames, expected);
    assert.equal(initial.ready.frame, 0);
    let g=1;
    const hits=[], misses=[], churn=[];
    await collect(1,++g); // cache frames 0 and 1
    for (let i=0;i<24;i++) hits.push(await collect(i%2,++g));
    assert(hits.every(x=>x.cacheHit));
    for (const frame of sample(24,5)) misses.push(await collect(frame,++g));
    assert(misses.every(x=>!x.cacheHit));
    console.log(JSON.stringify({seekInterim:{firstReadyMs:initial.ready.now-initial.open, indexMs:initial.index.now-initial.open,
      bufferedSource:!!initial.ready.bufferedSource, hitMs:quantile(hits.map(x=>x.now-x.started)),
      missMs:quantile(misses.map(x=>x.now-x.started)), missMetadataMs:quantile(misses.map(x=>x.metadata-x.started))}}));
    whole.push(rss());
    const count = Number(process.env.ATOM3D_SEEK_CHURN || 120);
    for (const frame of sample(count,151)) {
      churn.push(await collect(frame,++g));
      if (churn.length % 20 === 0) whole.push(rss());
    }
    const from = expected - 12;
    await collect(from,++g);
    await js('document.querySelector("#trajectory-play").click()');
    await poll('trajectoryProbe.ready.some(x=>x.frame===' + (expected-1) + ' && x.generation>' + g + ')',30000);
    const playback = await js('trajectoryProbe.ready.filter(x=>x.generation>' + g + ')');
    assert.equal(playback.length,11);
    const spacing = key => quantile(playback.slice(1).map((x,i)=>x[key]-playback[i][key]));
    await js('document.querySelector("#demo").click()');
    await sleep(1000);
    const afterClose = rss();
    await send('Page.reload', {ignoreCache:false});
    await poll('document.querySelector("#trajectory-file") && !document.querySelector("#trajectory-file").disabled && !window.trajectoryProbe');
      await js(probeSource);
    await choose(resolve(realTrajectory), '#trajectory-file');
    await poll('trajectoryProbe.ready.length');
    const afterReopen = rss();
    trajectoryBenchmark = {frames:expected, firstReadyMs:initial.ready.now-initial.open,
        indexCompleteMs:initial.index.now-initial.open,
        cacheHitToReadyMs:quantile(hits.map(x=>x.now-x.started)),
        cacheMissToReadyMs:quantile(misses.map(x=>x.now-x.started)),
        missToMetadataMs:quantile(misses.map(x=>x.metadata-x.started)),
        playbackReadyIntervalsMs:spacing('now'), playbackStartIntervalsMs:spacing('started'),
        wasmHighWaterMiB: Math.max(...[initial.ready,...hits,...misses,...churn].map(x=>x.wasmBytes))/1048576,
        wasmChurnMiB:churn.filter((_,i)=>i%20===19).map(x=>x.wasmBytes/1048576),
        processTreeRssMiB:whole.map(x=>Math.round(x/1024)),
        afterCloseRssMiB:Math.round(afterClose/1024),afterReopenRssMiB:Math.round(afterReopen/1024)};
    console.log(JSON.stringify({trajectoryBenchmark,
      caveat:'ready means the canvas sample is installed, not physical presentation; RSS summed across isolated Chrome tree includes shared pages.'
    },null,2));
    await finishRss('trajectory');
  }

  if (process.env.ATOM3D_LATTICE === '1') {
    const el = id => 'document.getElementById(' + JSON.stringify(id) + ')';
    const text = id => js(el(id) + '.textContent');
    await js(el('lattice-panel') + '.querySelector("summary").click()');
    assert.equal(await js(el('lattice-panel') + '.open'), true);
    assert.match(await text('lattice-parameters'), /α 90.000°/);
    assert.match(await text('lattice-pbc'), /a 开 · b 开 · c 开/);

    // Observe the real render pass. A cell box is a 24-vertex line list.
    await js(`(() => {
      window.latticeDraws = [];
      const original = GPURenderPassEncoder.prototype.draw;
      GPURenderPassEncoder.prototype.draw = function (...args) {
        latticeDraws.push(args[0]); return original.apply(this, args);
      };
    })()`);
    await js('latticeDraws.length=0;' + el('reset') + '.click()');
    await poll('latticeDraws.includes(24)');
    await js('latticeDraws.length=0;' + el('lattice-visible') + '.click()');
    await poll('latticeDraws.length > 0');
    assert.equal(await js('latticeDraws.includes(24)'), false);
    await js('latticeDraws.length=0;' + el('lattice-visible') + '.click()');
    await poll('latticeDraws.includes(24)');
    await js('latticeDraws.length=0;' + el('lattice-repeat-a') + '.value=0;' + el('lattice-apply') + '.click()');
    assert.match(await text('lattice-feedback'), /正整数/);
    await js(el('lattice-repeat-a') + '.value=1000000;' + el('lattice-apply') + '.click()');
    assert.match(await text('lattice-feedback'), /2,000 万/);
    for (const [axis, val] of [['a',2],['b',3],['c',4]]) {
      await js(el('lattice-repeat-' + axis) + '.value=' + val);
    }
    await js(el('lattice-apply') + '.click()');
    await poll(state('importState') + ' === "complete" && ' + state('importFirstPreviewMs'));
    assert.equal((await metrics()).importDeclared, '672');
    assert.equal((await metrics()).importParsed, '28');
    assert.match(await text('lattice-basis'), /超胞 2 × 3 × 4 · 下列为源晶胞/);

    const skew = join(root, 'lattice-skew.extxyz');
    await writeFile(skew, '1\nLattice="2 0 0 1 3 0 -1 1 4" Origin="2 4 4" pbc="T F T" Properties=species:S:1:pos:R:3\nFe 3 6 6\n');
    await choose(skew);
    await poll(state('importState') + ' === "complete" && ' + state('importFirstPreviewMs'));
    assert.match(await text('lattice-parameters'), /a 2.00000 · b 3.16228 · c 4.24264 Å/);
    assert.match(await text('lattice-parameters'), /体积 24.00000 Å³/);
    assert.match(await text('lattice-pbc'), /a 开 · b 关 · c 开/);
    assert.match(await text('lattice-basis'), /晶胞原点 \[2.000000, 4.000000, 4.000000\]/);
    const point = await js(`(() => {
      const r = ${canvas}.getBoundingClientRect(); return {x:r.x+r.width/2,y:r.y+r.height/2};
    })()`);
    await send('Input.dispatchMouseEvent', { type:'mousePressed', ...point, button:'left', clickCount:1 });
    await send('Input.dispatchMouseEvent', { type:'mouseReleased', ...point, button:'left', clickCount:1 });
    await poll('!' + el('lattice-fractional') + '.hidden');
    assert.match(await text('lattice-fractional'), /\[0.500000, 0.500000, 0.500000\]/);

    assert.match(await text('selection'), /Fe · \(3.0000, 6.0000, 6.0000\)/);

    const plain = join(root, 'no-lattice.xyz');
    await writeFile(plain, '1\nPlain XYZ\nH 0 0 0\n');
    await choose(plain);
    await poll(state('importState') + ' === "complete" && ' + state('importFirstPreviewMs'));
    assert.equal(await js(el('lattice-panel') + '.hidden'), true);
    assert.equal(await js(el('lattice-fractional') + '.hidden'), true);
    const trajectory = join(root, 'variable-lattice.extxyz');
    await writeFile(trajectory, [2, 4].map(n =>
      `1\nLattice="${n} 0 0 0 3 0 0 0 4" Origin="${n} 0 0" Properties=species:S:1:pos:R:3\nFe ${n+1} 1 1\n`).join(''));
    await choose(trajectory, '#trajectory-file');
    const frameReady = n => state('trajectoryState') + ' === "ready" && ' + state('trajectoryFrame') + ' === "' + n + '"';
    await poll(frameReady(0));
    assert.match(await text('lattice-parameters'), /体积 24.00000 Å³/);
    assert.match(await text('lattice-pbc'), /未标注/);
    await js(`(() => {
      let s = ${el('trajectory-slider')}; s.value = 1;
      s.dispatchEvent(new Event('input', {bubbles:true}));
    })()`);
    await poll(frameReady(1));
    assert.match(await text('lattice-parameters'), /体积 48.00000 Å³/);
    assert.match(await text('lattice-basis'), /晶胞原点 \[4.000000, 0.000000, 0.000000\]/);
    console.log('Lattice: WebGPU toggle, 2×3×4 replicas, skewed cell/PBC, fractional pick, XYZ reset and changing trajectory lattice passed.');
    // Reset the scene and test hooks before running other smoke scenarios.
    await send('Page.navigate', { url });
    await poll('document.querySelector("#file") && !document.querySelector("#file").disabled');
    if (probeSource) await js(probeSource);
  }

  let periodic = null;
  if (process.env.ATOM3D_PERIODIC === '1') {
    beginRss();
    // Skewed synthetic cell in a real isolated Worker, then exercise the public
    // buttons and exact pointer picking with the independently loaded source data.
    const skew = await js(`new Promise((resolve, reject) => {
      const pkg = new URL('./pkg/structure.js', location.href).href;
      const program = \`import init, { PeriodicCrystal } from \${JSON.stringify(pkg)};
        try {
          await init();
          const source = {lattice:{matrix:[[2,0,0],[1,3,0],[-1,1,4]]},
            sites:[{xyz:[0.4,0.2,0.1],species:[{element:'Fe',occu:1}]}]};
          const cell = PeriodicCrystal.from_json(JSON.stringify(source), 2, 3, 2);
          const bytes = cell.snapshot([2,3,2,0.1,0,0,0,1,10,10]);
          postMessage({count:cell.declared(), bytes}, [bytes.buffer]); cell.free();
        } catch (e) { postMessage({error: String(e)}); }\`;
      const workerUrl = URL.createObjectURL(new Blob([program], { type: 'text/javascript' }));
      const worker = new Worker(workerUrl, {type:'module'});
      const finish = () => { worker.terminate(); URL.revokeObjectURL(workerUrl); };
      worker.onerror = e => { finish(); reject(new Error(e.message)); };
      worker.onmessage = ({data}) => {
        finish();
        if (data.error) return reject(new Error(data.error));
        const view = new DataView(data.bytes.buffer, data.bytes.byteOffset, data.bytes.byteLength);
        const rows = [];
        for (let offset=0; offset<view.byteLength; offset+=29) {
          rows.push([view.getUint32(offset,true), ...[4,12,20].map(j=>view.getFloat64(offset+j,true))]);
        }
        resolve({count:data.count, rows});
      };
    })`);
    assert.equal(skew.count, 12);
    assert.equal(skew.rows.length, 12);
    assert.equal(new Set(skew.rows.map(row => row[0])).size, 12);
    for (const [id, x, y, z] of skew.rows) {
      const [i,j,k] = [id % 2, Math.floor(id / 2) % 3, Math.floor(id / 6)];
      for (const [actual, expected] of [[x,0.4+2*i+j-k],[y,0.2+3*j+k],[z,0.1+4*k]])
        assert(Math.abs(actual - expected) < 1e-11);
    }
    const source = JSON.parse(await readFile(process.env.ATOM3D_CELL_JSON ||
      new URL('../../public/structures/LiFePO4.json', import.meta.url), 'utf8'));
    if (native) {
      await js('(()=>{const c=' + canvas + ';c.style.cssText="position:fixed;left:0;top:0;width:1920px;height:1080px";return true})()');
      await poll(canvas + '.width === 1920 && ' + canvas + '.height === 1080');
    }
    const results = [];
    for (const repeat of [8, 71]) {
      await js('document.querySelector("#repeat-' + repeat + '").click()');
      await poll(state('importState') + ' === "complete" && ' + state('importFirstPreviewMs'));
      const m = await metrics();
      assert.equal(Number(m.importDeclared), repeat ** 3 * source.sites.length);
      assert.equal(Number(m.importParsed), source.sites.length);
      assert(+m.importDrawn <= 24576 && +m.importDrawn > 0);
      if (repeat === 8) assert.equal(+m.importDrawn, +m.importDeclared);
      const rect = await js('(()=>{let r=' + canvas + '.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2,w:r.width,h:r.height}})()');
      let picked;
      const offsets = [0, 0.013, -0.013, 0.026, -0.026, 0.05, -0.05, 0.07, -0.07];
      for (const dx of offsets) {
        for (const dy of offsets) {
          const x = rect.x + dx * rect.w, y = rect.y + dy * rect.h;
          await send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: 1 });
          await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: 1 });
          picked = (await js('document.querySelector("#selection").textContent')).match(/#(\d+) · 副本 \[(\d+), (\d+), (\d+)\] · ([A-Za-z]+) · \(([^)]+)\)/);
          if (picked) break;
        }
        if (picked) break;
      }
      assert(picked, 'no visible replica picked');
      const image = picked.slice(2,5).map(Number);
      assert(image.every(i => i >= 0 && i < repeat) && image.some(i => i !== 0));
      const atom = source.sites[Number(picked[1])-1];
      assert.equal(picked[5], atom.species[0].element);
      for (const [axis, n] of picked[6].split(',').map(Number).entries()) {
        const expected = image.reduce((p, r, i) => p + r*source.lattice.matrix[i][axis], atom.xyz[axis]);
        assert(Math.abs(n - expected) <= 0.000051, 'wrong replica coordinates');
      }
      results.push({ repeat, ...await metrics(), picked: picked[0] });
    }
    const before = Number((await metrics()).snapshotSequence);
    const cadence = await js('new Promise(resolve=>{const ds=[];let last=0;let n=0;const c=' + canvas +
      ';const step=t=>{if(last && n>=30)ds.push(t-last);last=t;c.dispatchEvent(new KeyboardEvent("keydown",{key:n%120<60?"ArrowRight":"ArrowLeft",bubbles:true}));if(++n<210){requestAnimationFrame(step)}else{const sorted=[...ds].sort((a,b)=>a-b);resolve({frames:ds.length,rawIntervalsMs:ds,p50:sorted[Math.floor(ds.length/2)],p95:sorted[Math.ceil(ds.length*.95)-1],max:sorted.at(-1),canvas:[c.width,c.height],dpr:devicePixelRatio,visibility:document.visibilityState,focused:document.hasFocus()})}};requestAnimationFrame(step)})');
    const snapshots = Number((await metrics()).snapshotSequence) - before;
    assert(snapshots > 8, 'camera movement did not refresh Worker samples');
    periodic = { skew: '12 coordinates checked in WASM Worker', results, cadence, snapshots };
    await js('document.querySelector("#reset").click()');
    await poll(state('snapshotSequence') + ' > ' + (before + snapshots));
    if (native) await js(canvas + '.removeAttribute("style")');
    await finishRss('periodic');
  }

  if (process.env.ATOM3D_TRAJECTORY === '1') {
    const fileId = '9007199254740993';
    const frames = [
      '2\r\nProperties=species:S:1:pos:R:3:id:I:1 label="α" step=0\r\nLi 1.1 0 0 9007199254740992\r\nLi 5.9 0 0 9007199254740993\r\n',
      '2\nProperties=id:I:1:pos:R:3:species:S:1 step=5\n9007199254740993 6.9 0 0 Li\n9007199254740992 2.1 0 0 Li\n',
      '1\nProperties=species:S:1:pos:R:3:id:I:1 step=10\nLi 3.1 0 0 9007199254740992',
    ];
    const trajectory = await js(`new Promise((resolve, reject) => {
      const url = new URL('./trajectory-worker.js', location.href).href;
      // Introduce a deterministic slow read for frame 2 to exercise an actual
      // in-flight obsolete seek. Read stream bytes are still the original File.
      const boot = 'const stream = Blob.prototype.stream; ' +
        'Blob.prototype.stream = function() { ' +
        ' if (this.size !== 75) return stream.call(this);' +
        ' const input = stream.call(this).getReader();' +
        ' return new ReadableStream({type:"bytes", async pull(c) {' +
        '   await new Promise(r => setTimeout(r, 100));' +
        '   const item = await input.read();' +
        '   if (item.done) c.close(); else c.enqueue(item.value);' +
        ' }, cancel() { return input.cancel(); }});' +
        '}; await import(' + JSON.stringify(url) + '); postMessage({kind:"boot"});';
      const workerURL = URL.createObjectURL(new Blob([boot], {type:'text/javascript'}));
      const worker = new Worker(workerURL, {type:'module'});
      const cut = () => { worker.terminate(); URL.revokeObjectURL(workerURL); };
      const timer = setTimeout(() => { cut(); reject(new Error('trajectory test timeout')); }, 10000);
      const packets = [];
      const meta = new Map();
      const seek = (frame, generation, centered = false) => worker.postMessage({
        kind:'seek', frame, generation, fileId:${JSON.stringify(fileId)},
        params: new Float64Array([0,0,0,0.1,0,0,0,1,centered ? 0.2 : 10,10]),
      });
      worker.onerror = e => { clearTimeout(timer); cut(); reject(new Error(e.message)); };
      worker.onmessage = ({data}) => {
        if (data.kind === 'boot') worker.postMessage({
          kind:'open', extended:true, file:new File(${JSON.stringify(frames)},'trajectory.extxyz'),
        });
        if (data.kind === 'index' && data.done && data.frames === 3) seek(0, 1);
        if (data.kind === 'error' || data.kind === 'seek-error') {
          clearTimeout(timer); cut(); reject(new Error(data.error));
        }
        if (data.kind === 'frame') meta.set(data.generation, data);
        if (data.kind !== 'snapshot') return;
        const raw = new DataView(data.bytes.buffer, data.bytes.byteOffset, data.bytes.byteLength);
        const sample = [];
        for (let at=0; at<raw.byteLength; at+=37)
          sample.push([raw.getUint32(at,true), raw.getFloat64(at+4,true), raw.getBigInt64(at+29,true).toString()]);
        packets.push({generation:data.generation, frame:data.frame, row:data.row, sample,
          cacheHit:meta.get(data.generation).cacheHit});
        if (data.generation === 1) { seek(2, 2); setTimeout(() => seek(1, 3, true), 20); }
        if (data.generation === 3) seek(2, 4);
        if (data.generation === 4) seek(1, 5);
        if (data.generation === 5) {
          clearTimeout(timer); cut(); resolve({packets, metadata:[...meta.keys()]});
        }
      };
    })`);
    assert.deepEqual(trajectory.metadata, [1,3,4,5], 'obsolete generation published metadata');
    const [first, hidden, absent, cached] = trajectory.packets;
    assert.equal(first.row, 1);
    assert.deepEqual(first.sample.find(row => row[2] === fileId), [1, 5.9, fileId]);
    assert.equal(hidden.row, 0);
    assert(!hidden.sample.some(row => row[2] === fileId), 'narrow view should hide selected point');
    assert.equal(absent.row, -1);
    assert.equal(absent.sample[0][2], '9007199254740992');
    assert(cached.cacheHit, 'returning frame should use the bounded cache');
    assert.deepEqual(cached.sample.find(row => row[2] === fileId), [0, 6.9, fileId]);
    console.log('Trajectory Worker: mixed newline index, reordered 64-bit IDs, hidden/absent, obsolete seek and cache verified.');
    const file = join(root, 'trajectory.extxyz');
    await writeFile(file, frames.join(''));
    await choose(file, '#trajectory-file');
    const ready = frame => state('trajectoryState') + ' === "ready" && ' + state('trajectoryFrame') + ' === "' + frame + '"';
    await poll(ready(0) + ' && !document.querySelector("#trajectory-slider").disabled');
    const coords = await js('(()=>{let r=' + canvas + '.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2,w:r.width,h:r.height}})()');
    const height = 1.1 / Math.min(coords.w / coords.h, 1);
    const width = height * coords.w / coords.h;
    const px = coords.x + Math.cos(-0.42) * 0.9 * coords.w / (2 * width);
    const py = coords.y - Math.sin(0.32) * Math.sin(-0.42) * 0.9 * coords.h / (2 * height);
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x:px, y:py, button:'left', clickCount:1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x:px, y:py, button:'left', clickCount:1 });
    await poll('document.querySelector("#selection").textContent.includes("9007199254740993")');
    await js('document.querySelector("#trajectory-play").click()');
    await poll(ready(2));
    await poll('document.querySelector("#selection").textContent.includes("此 ID 不在当前帧")');
    const input = frame => js('(()=>{const slider=document.querySelector("#trajectory-slider");slider.value=' + frame +
      ';slider.dispatchEvent(new Event("input",{bubbles:true}));return true})()');
    await input(1);
    await poll(ready(1));
    await poll('document.querySelector("#selection").textContent.includes("9007199254740993") && document.querySelector("#selection").textContent.includes("6.9000")');
    const plain = join(root, 'trajectory.xyz');
    await writeFile(plain, '1\nfirst\nH 0 0 0\n1\nsecond\nHe 0 0 0');
    await choose(plain, '#trajectory-file');
    await poll(ready(0) + ' && !document.querySelector("#trajectory-slider").disabled');
    const center = await js('(()=>{let r=' + canvas + '.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})()');
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', ...center, button:'left', clickCount:1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', ...center, button:'left', clickCount:1 });
    await poll('document.querySelector("#selection").textContent.includes(" · H · ")');
    await input(1);
    await poll(ready(1));
    await poll('document.querySelector("#selection").textContent === "未选中原子"');
    console.log('Trajectory UI: real local file picker, play, back seek and safe no-ID selection verified.');
  }

  if (process.env.ATOM3D_BONDS === '1') {
    const enabled = 'document.querySelector("#bonds")';
    await poll('!' + enabled + '.disabled');
    await js(enabled + '.click()');
    await js('document.querySelector("#demo").click()');
    await poll(state('bondCount') + ' > 0');
    assert.match(await js('document.querySelector("#structure").textContent'), /LiFePO/);
    const water = join(root, 'water-bonds.xyz');
    await writeFile(water, '4\nwater plus an isolated hydrogen\nO 0 0 0\nH 0.9572 0 0\nH -0.239 0.927 0\nH 15 15 15\n');
    await choose(water);
    await poll(state('importState') + ' === "complete" && ' + state('bondCount') + ' === "2"');
    assert.equal((await metrics()).bondTruncated, '0');
    const unchangedBefore = await metrics();
    await js(canvas+'.dispatchEvent(new KeyboardEvent("keydown",{key:"ArrowRight",bubbles:true}))');
    await poll(state('snapshotReused')+' > '+(+unchangedBefore.snapshotReused || 0));
    const unchangedAfter=await metrics();
    assert.equal(unchangedAfter.snapshotPayloads,unchangedBefore.snapshotPayloads,'unchanged checkbox view re-uploaded data');
    assert.equal(unchangedAfter.bondInstanceBytes,'16','two indexed bonds need 16 bytes');
    await js(enabled+'.click()');
    await poll('!'+state('bondCount'));
    await js(enabled+'.click()');
    await poll(state('bondCount')+' === "2"');

    const geometry = '1.00 0 0\n-1.00 0 0\n0 1.00 0\n0 -1.00 0\n0 0 1.20';
    const five = join(root, 'five-neighbors.xyz');
    await writeFile(five, '6\nover-coordinated test carbon\nC 0 0 0\n' + geometry.split('\n').map(p=>'H '+p).join('\n')+'\n');
    await choose(five);
    await poll(state('importState') + ' === "complete" && ' + state('bondProfile') + ' === "1" && ' + state('bondCount') + ' === "4"');
    const mode = (value) => js('(()=>{const s=document.querySelector("#bond-mode");s.value='+
      JSON.stringify(value)+';s.dispatchEvent(new Event("change",{bubbles:true}));})()');
    await mode('coordination');
    await poll(state('bondProfile') + ' === "2" && ' + state('bondCount') + ' === "5"');
    await mode('auto');
    await poll(state('bondProfile') + ' === "1" && ' + state('bondCount') + ' === "4"');
    const fixedGraph = await js(`new Promise((resolve,reject)=>{
      const worker = new Worker('./xyz-worker.js',{type:'module'});
      const view = width => new Float64Array([0,0,0,1,0,0,0,1,width,3]);
      worker.onmessage = ({data})=>{
        if(data.kind==='error') { worker.terminate(); reject(new Error(data.error)); }
        if(data.kind==='progress' && data.done)
          worker.postMessage({kind:'view',seq:1,bonds:true,bondMode:1,params:view(3)});
        if(data.kind==='snapshot' && data.seq===1)
          worker.postMessage({kind:'view',seq:2,bonds:true,bondMode:1,params:view(0.55)});
        if(data.kind==='snapshot' && data.seq===2) {
          const rows=new DataView(data.bytes.buffer,data.bytes.byteOffset,data.bytes.byteLength);
          const ids=[];
          for(let at=0;at<rows.byteLength;at+=29)ids.push(rows.getUint32(at,true));
          const links=Array.from(data.bonds.slice(2),index=>ids[index]);
          worker.terminate();
          resolve({ids,links});
        }
      };
      worker.postMessage({kind:'open',file:new File(['6\\nfixture\\nC 0 0 0\\nH 1 0 0\\nH -1 0 0\\nH 0 1 0\\nH 0 -1 0\\nH 0 0 1.2\\n'],'carbon.xyz')});
    })`);
    assert(fixedGraph.ids.includes(5) && !fixedGraph.links.includes(5), 'visible weaker contact was promoted after culling');
    assert.equal(fixedGraph.links.length, 4);
    const crystalProbe = await js(`new Promise((resolve,reject)=>{
      const worker = new Worker('./xyz-worker.js',{type:'module'});
      worker.onmessage = ({data})=>{
        if(data.kind==='error') { worker.terminate(); reject(new Error(data.error)); }
        if(data.kind==='progress' && data.done)
          worker.postMessage({kind:'view',seq:1,bonds:true,bondMode:2,params:new Float64Array([0,0,0,.1,0,0,0,1,3,3])});
        if(data.kind==='snapshot'){
          const rows=new DataView(data.bytes.buffer,data.bytes.byteOffset,data.bytes.byteLength);
          const ids=[];
          for(let at=0;at<rows.byteLength;at+=29)ids.push(rows.getUint32(at,true));
          const links=[];
          for(let at=2;at<data.bonds.length;at+=2)links.push([ids[data.bonds[at]],ids[data.bonds[at+1]]]);
          worker.terminate(); resolve(links);
        }
      };
      worker.postMessage({kind:'crystal'});
    })`);
    // The canonical LiFePO4 source orders cation sites first, then O sites.
    assert(crystalProbe.length > 10);
    assert(crystalProbe.every(([a,b]) => (a < 12) !== (b < 12)), 'known like-sign crystal contacts survived');
    const oxide = join(root, 'signed-crystal.extxyz');
    await writeFile(oxide,'3\nLattice="7 0 0 0 7 0 0 0 7" pbc="T T T" Properties=species:S:1:pos:R:3:oxidation_state:I:1\nP 0 0 0 5\nLi 2.5 0 0 1\nO 0 -1.5 0 -2\n');
    await choose(oxide);
    await poll(state('importState') + ' === "complete" && ' + state('bondProfile') + ' === "2" && ' + state('bondCount') + ' === "1"');
    const ammonium = join(root, 'ammonium.extxyz');
    const nGeometry = ['0.60 0.60 0.60','-0.60 -0.60 0.60','-0.60 0.60 -0.60','0.60 -0.60 -0.60'];
    await writeFile(ammonium,'5\nProperties=species:S:1:pos:R:3:formal_charge:I:1\nN 0 0 0 1\n' +
      nGeometry.map(p=>'H '+p+' 0').join('\n')+'\n');
    await choose(ammonium);
    await poll(state('importState') + ' === "complete" && ' + state('bondProfile') + ' === "1" && ' + state('bondCount') + ' === "4"');
    const neutral = join(root, 'ammonium-without-charge.xyz');
    await writeFile(neutral,'5\nmetadata absent: neutral fallback\nN 0 0 0\n'+nGeometry.map(p=>'H '+p).join('\n')+'\n');
    await choose(neutral);
    await poll(state('importState') + ' === "complete" && ' + state('bondProfile') + ' === "1" && ' + state('bondCount') + ' === "3"');
    const moved = join(root, 'bonds-two-frames.xyz');
    await writeFile(moved, '2\nfirst\nC 0 0 0\nC 1.45 0 0\n2\nsecond\nC 0 0 0\nC 8 0 0\n');
    await choose(moved, '#trajectory-file');
    await poll(state('trajectoryFrame') + ' === "0" && ' + state('bondCount') + ' === "1" && !document.querySelector("#trajectory-slider").disabled');
    await js('(()=>{const s=document.querySelector("#trajectory-slider");s.value=1;s.dispatchEvent(new Event("input",{bubbles:true}));})()');
    await poll(state('trajectoryFrame') + ' === "1" && ' + state('bondCount') + ' === "0"');
    const rows = [];
    for(let k=0;k<24;k++)for(let j=0;j<32;j++)for(let i=0;i<32;i++)
      rows.push('C '+(i*1.45).toFixed(2)+' '+j*5+' '+k*5);
    const carbon = join(root,'carbon-grid.xyz');
    await writeFile(carbon, '24576\nspaced carbon chains\n'+rows.join('\n')+'\n');
    await choose(carbon);
    await poll(state('importState') + ' === "complete" && ' + state('bondCount'));
    const initialBondMetrics = await metrics();
    const previousSequence = +initialBondMetrics.snapshotSequence;
    await js('document.querySelector("#reset").click()');
    await poll(state('snapshotSequence') + ' > ' + previousSequence);
    const bondMetrics = await metrics();
    // Viewport/LOD may omit a few boundary atoms even after fitting;
    // each missing atom in these disjoint chains removes at most two edges.
    const missing = 24576 - +bondMetrics.importDrawn;
    assert(missing >= 0 && missing < 200);
    assert(+bondMetrics.bondCount >= 23808 - 2 * missing && +bondMetrics.bondCount <= 23808);
    assert.equal(bondMetrics.bondTruncated,'0');
    assert(+bondMetrics.bondCandidates < 12*24576);
    console.log(JSON.stringify({ workerBonds: {inputAtoms:24576,drawnAtoms:+bondMetrics.importDrawn,edges:+bondMetrics.bondCount,candidates:+bondMetrics.bondCandidates,coldComputeMs:+initialBondMetrics.bondMs,frameProjectionMs:+bondMetrics.bondMs, adapter:adapter.vendor}}));
    await js(enabled+'.click()');
    await poll('!' + state('bondCount'));
    await sleep(200);
    assert.equal((await metrics()).bondCount, undefined, 'stale packet reenabled bonds');
    console.log('Bonds: built-in, water, four-neighbor carbon, coordination mode, explicit N+, neutral N, trajectory switch, and 24,576 inputs verified.');
  }

  if (process.env.ATOM3D_BOND_FEATURE === '1') {
    const visible='document.querySelector("#bonds")';
    const infer='document.querySelector("#bond-inference")';
    const mode='document.querySelector("#bond-mode")';
    const status='document.querySelector("#bond-status").textContent';
    const fixture=name=>join(dist,'samples',name);
    const setMode = v=>js(`(()=>{const e=${mode};e.value='${v}';e.dispatchEvent(new Event('change'));})()`);
    const waitRender=()=>js('new Promise(ok=>requestAnimationFrame(()=>requestAnimationFrame(()=>ok(true))))');
    const image=async()=>{
      await waitRender();
      await sleep(150);
      const clip=await js(`(()=>{const r=${canvas}.getBoundingClientRect();return {
        x:Math.ceil(r.left),y:Math.ceil(r.top),width:Math.floor(r.width)-2,height:Math.floor(r.height)-2,scale:1};})()`);
      return (await send('Page.captureScreenshot',{format:'png',clip,captureBeyondViewport:true})).data;
    };
    await js(`(()=>{
      const Native=window.Worker,replayed=new WeakSet(),entries=[],workers=[];
      window.bondProbe={entries,workers,hold:null,restore(){window.Worker=Native;},
        replay(i,patch={}) {
          const data={...entries[i],...patch};
          const e=new MessageEvent('message',{data});replayed.add(e);workers.at(-1).dispatchEvent(e);
        }};
      window.Worker=class extends Native {
        constructor(url,options) {
          super(url,options);
          const trajectory=String(url).endsWith('trajectory-worker.js');
          if(!trajectory&&!String(url).endsWith('xyz-worker.js'))return;
          workers.push(this);
          this.addEventListener('message',e=>{
            const d=e.data;
            if(replayed.has(e)||d.kind!=='snapshot'||!(d.bonds instanceof Uint32Array))return;
            if(bondProbe.hold===(trajectory?'trajectory':d.bondExplicit?'file':'inferred')){
              bondProbe.hold=null;entries.push(d);e.stopImmediatePropagation();
            }
          });
        }
      };
    })()`);
    await js(`(()=>{if(!${infer}.checked)${infer}.click();if(!${visible}.checked)${visible}.click();})()`);
    await setMode('molecular');
    await choose(fixture('ethene.xyz'));
    await poll(state('bondSource')+' === "inferable" && '+state('bondExplicit')+' === "false" && '+state('bondDouble')+' === "1"');
    await js('bondProbe.hold="inferred"');
    await setMode('coordination');
    await poll('bondProbe.entries.length===1');
    // The old response is still the one in flight, but inference is now off.
    await js(infer+'.click();bondProbe.replay(0)');
    await poll('!'+state('bondCount')+' && '+status+'.includes("已关闭成键推断")');
    await waitRender();
    assert.equal((await metrics()).bondExplicit,undefined);
    await js(infer+'.click()');
    await poll(state('bondProfile')+' === "2"');
    await js('bondProbe.hold="inferred"');
    await setMode('molecular');
    await poll('bondProbe.entries.length===2');
    await js(visible+'.click();bondProbe.replay(1)');
    await waitRender();
    assert.equal((await metrics()).bondCount,undefined,'hide let a late response repaint');
    await js(visible+'.click()');
    await poll(state('bondDouble')+' === "1"');

    // Change mode again with a late old-profile packet; no older scope may
    // apply even if this document still has the same atom coordinates.
    await js('bondProbe.hold="inferred"');
    await setMode('coordination');
    await poll('bondProbe.entries.length===3');
    await setMode('molecular');
    assert.equal(await js(`(()=>{bondProbe.replay(2);return ${state('bondCount')};})()`),undefined,
      'superseded inference profile painted synchronously');
    await poll(state('bondDouble')+' === "1"');

    await js(infer+'.click();bondProbe.hold="file"');
    await choose(fixture('ethene.sdf'));
    await poll('bondProbe.entries.length===4');
    assert.equal(await js(infer+'.checked'),false,'inference preference did not survive import');
    assert.equal(await js(mode+'.disabled'),true);
    const crossed=await js(`(()=>{const p=bondProbe;p.replay(1,{seq:p.entries[3].seq});return ${state('bondCount')};})()`);
    assert.equal(crossed,undefined,'old document painted after colliding sequence number');
    await js('bondProbe.replay(3)');
    await poll(state('bondSource')+' === "file" && '+state('bondCount')+' === "5" && '+state('bondDouble')+' === "1"');
    const verifyPixels = process.env.ATOM3D_BOND_PIXELS==='1';
    const shown=verifyPixels ? await image() : null;
    await setMode('coordination'); // attempted event from a disabled inference control
    assert.equal((await metrics()).bondDouble,'1','mode change cleared a file double bond');
    await js(visible+'.click()');
    await poll('!'+state('bondCount')+' && '+state('bondSource')+' === "file"');
    if(verifyPixels) assert.notEqual(await image(),shown,'hide all did not hide file bond pixels');
    await js(visible+'.click()');
    await poll(state('bondDouble')+' === "1"');
    if(verifyPixels) assert.equal(await image(),shown,'restored file topology drew different pixels');

    await choose(fixture('no-explicit-bonds.sdf'));
    await poll(state('bondExplicit')+' === "true" && '+state('bondCount')+' === "0"');
    await js(`${canvas}.dispatchEvent(new WheelEvent('wheel',{deltaY:-120}));${visible}.click();${visible}.click()`);
    await poll(state('bondCount')+' === "0" && '+state('bondExplicit')+' === "true"');
    assert.equal((await metrics()).bondInstanceBytes,'0');
    assert.match(await js(status),/文件原始键/);

    await choose(fixture('bonds-two-frames.xyz'),'#trajectory-file');
    await poll(state('trajectoryFrame')+' === "0" && '+state('trajectoryState')+' === "ready"');
    await js('bondProbe.hold="trajectory";'+infer+'.click()');
    await poll('bondProbe.entries.length===5');
    await js(`(()=>{bondProbe.hold='trajectory';const e=document.querySelector('#trajectory-slider');
      e.value='1';e.dispatchEvent(new Event('input'));})()`);
    await poll('bondProbe.entries.length===6');
    const oldFrame=await js(`(()=>{const p=bondProbe;p.replay(4,{view:p.entries[5].view});
      return ${state('trajectoryState')}==='loading' && !${state('bondCount')};})()`);
    assert.equal(oldFrame,true,'old frame inference painted over a pending seek');
    await js('bondProbe.replay(5)');
    await poll(state('trajectoryFrame')+' === "1" && '+state('bondCount')+' === "0"');

    // Project a nonempty explicit graph out of view; no edges in the current
    // render packet are not the same thing as no topology in the file.
    const projection=await js(`(async()=>{
      bondProbe.restore();
      const file=new File([await (await fetch('./samples/ethene.sdf')).text()],'m.sdf');
      const w=new Worker('./xyz-worker.js',{type:'module'});
      return new Promise((ok,bad)=>{
        const timer=setTimeout(()=>{w.terminate();bad(Error('projection timeout'));},10000);
        w.onmessage=({data:d})=>{
          if(d.kind==='error'){clearTimeout(timer);w.terminate();bad(Error(d.error));}
          if(d.kind==='progress'&&d.done)w.postMessage({kind:'view',seq:1,bonds:true,bondMode:2,
            params:new Float64Array([50,50,50,1,0,0,0,1,.1,.1])});
          if(d.kind==='snapshot'){clearTimeout(timer);w.terminate();
            ok({explicit:d.bondExplicit,pairs:d.bonds.length,orders:d.bondOrders.length});}
        };
        w.postMessage({kind:'molfile',file});
      });
    })()`);
    assert.deepEqual(projection,{explicit:true,pairs:2,orders:0});
    // Restore defaults for independent legacy test blocks later in this runner.
    await choose(fixture("exact-one.xyz"));
    await poll(state('importState')+' === "complete" && '+state('bondSource')+' === "inferable"');
    await js(`(()=>{if(!${infer}.checked)${infer}.click();if(${visible}.checked)${visible}.click();})()`);
    await setMode('auto');
    console.log('Bond feature: independent inference and visibility, exact file double restored, zero declared/projected edges authoritative, and old policy/document/frame replies rejected.');
  }

  if (process.env.ATOM3D_SAMPLES === '1') {
    const stage = async label => {
      await js('(()=>{const box=document.querySelector("#sample-select"); const option=[...box.options].find(o=>o.textContent.includes('+JSON.stringify(label)+'));if(!option)throw Error("sample not listed");box.value=option.value;box.dispatchEvent(new Event("change",{bubbles:true}));document.querySelector("#sample-open").click();})()');
    };
    await js('document.querySelector("#sample-menu").showPopover()');
    await poll('!document.querySelector("#sample-select").disabled');
    await stage('乙烯 SDF · 文件自带双键');
    await poll(state('importState')+' === "complete" && '+state('bondExplicit')+' === "true" && '+state('bondDouble')+' === "1"');
    assert((await metrics()).bondCount==='5');
    const download = await js('document.querySelector("#sample-download").href');
    assert.equal(new URL(download).origin,origin);
    assert((await fetch(download)).ok,'sample is not downloadable');
    await stage('乙炔 SDF');
    await poll(state('bondExplicit')+' === "true" && '+state('bondTriple')+' === "1"');
    await stage('苯 SDF');
    await poll(state('bondExplicit')+' === "true" && '+state('bondAromatic')+' === "6"');
    await stage('明确无键');
    await poll(state('bondExplicit')+' === "true" && '+state('bondCount')+' === "0"');
    await stage('乙烯 XYZ');
    await poll(state('bondExplicit')+' === "false" && '+state('bondDouble')+' === "1"');
    await stage('斜晶胞');
    await poll(state('importState')+' === "complete" && document.querySelector("#structure").textContent.includes("skew.extxyz")');
    await stage('跨帧追踪 ID');
    await poll(state('trajectoryState')+' === "ready" && !document.querySelector("#trajectory-slider").disabled');
    await stage('LiFePO₄ · 28');
    await poll(state('importState')+' === "complete" && document.querySelector("#structure").textContent.includes("LiFePO4.json")');
    console.log('Samples: dropdown, same-origin download, explicit zero/double/triple/aromatic, inferred ethene double, typed crystal and trajectory passed.');
    if (process.env.ATOM3D_VERIFY_BIG === '1') {
      for (const [name, size] of [
        ['ten-million.xyz',268622534],
        ['au-11222395.xyz',254992270],
        ['glassGAP7K-no-quippy-prefix.extxyz',97013052],
      ]) {
        const item = new URL('/atom-3d/sample-data/v1/'+name,url);
        const response = await fetch(item,{method:'HEAD'});
        assert.equal(response.status,200);
        assert.equal(+response.headers.get('content-length'),size);
        const range = await fetch(item,{headers:{Range:'bytes=0-63'}});
        assert.equal(range.status,206);
        const first=await range.text();
        assert(/^\d+\n/.test(first),name);
        console.log(name+' static length and Range verified: '+size);
      }
    }
    await js('document.querySelector("#bonds").click()');
    await poll('!'+state('bondCount'));
  }

  let atomChunkArena = 0, atomChunkCapacity = 0;
  if (uploadChunks) {
    const priorCapacity = await js('atomUploadWrites.at(-1)?.[3] ?? 0');
    const file = join(root, 'atom-upload-8193.xyz');
    const n = 8193;
    const lines = Array.from({length:n}, (_,i) => `${i % 2 ? 'O':'C'} ${i%121} ${Math.floor(i/121)} 0`);
    await writeFile(file, [n, 'chunked upload smoke', ...lines, ''].join('\n'));
    await choose(file);
    await poll(state('importState') + ' === "complete" && ' + state('importDrawn') + ' === "8193"');
    await poll('atomUploadDraws.at(-1)?.[2] === 8193');
    const result = await js('({draw:atomUploadDraws.at(-1),writes:atomUploadWrites.slice(-3)})');
    atomChunkArena = result.draw[0];
    atomChunkCapacity = Math.max(priorCapacity, 196608);
    assert.deepEqual(result.draw, [atomChunkArena,6,8193,0]);
    assert.deepEqual(result.writes, [
      [atomChunkArena,0,65536,atomChunkCapacity],
      [atomChunkArena,65536,65536,atomChunkCapacity],
      [atomChunkArena,131072,16,atomChunkCapacity],
    ]);
    console.log('Atom upload: three contiguous writes into one shared arena; one 8193-instance draw.');
  }

  const single = join(root, 'exact-one.xyz');
  await writeFile(single, '1\r\nsmoke\r\nAu 2.5 -3.125 1.25');
  await choose(single);
  await poll(state('importState') + ' === "complete" && ' + state('importFirstPreviewMs'));
  assert.equal((await metrics()).importDrawn, '1');
  if (uploadChunks) {
    await poll('atomUploadDraws.at(-1)?.[2] === 1');
    assert.deepEqual(await js('atomUploadDraws.at(-1)'),[atomChunkArena,6,1,0]);
    assert.deepEqual(await js('atomUploadWrites.at(-1)'),[atomChunkArena,0,16,atomChunkCapacity]);
  }
  const { x, y } = await js('(()=>{let r=' + canvas + '.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})()');
  await send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: 1 });
  await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: 1 });
  await poll('document.querySelector("#selection").textContent.includes("2.5000, -3.1250, 1.2500")');
  assert.match(await js('document.querySelector("#selection").textContent'), /#1.*Au/);
  assert((await metrics()).importFirstPickMs);

  if (process.env.ATOM3D_PICK_GUARD === '1') {
    const beforeSubmit = await js(`(()=>{
      const c=document.querySelector('#scene'), r=c.getBoundingClientRect();
      const p={pointerId:123,isPrimary:true,button:0,clientX:r.left+r.width/2,clientY:r.top+r.height/2};
      c.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));
      // Fit reuploads the same visible atom slot. Its replacement must not
      // become pickable until the next successful draw, even at the same pixel.
      document.querySelector('#reset').click();
      c.dispatchEvent(new PointerEvent('pointerdown',p));
      c.dispatchEvent(new PointerEvent('pointerup',p));
      return document.querySelector('#selection').textContent;
    })()`);
    assert.equal(beforeSubmit, '未选中原子', 'accepted a pick against a not-yet-submitted model');
    await js('new Promise(ok=>requestAnimationFrame(()=>requestAnimationFrame(()=>ok(true))))');
    await send('Input.dispatchMouseEvent', {type:'mousePressed', x, y, button:'left', clickCount:1});
    await send('Input.dispatchMouseEvent', {type:'mouseReleased', x, y, button:'left', clickCount:1});
    await poll('document.querySelector("#selection").textContent.includes("2.5000, -3.1250, 1.2500")');
    console.log('Picking: rejects the unpublished fitted model, then resolves the same scientific atom after draw.');
  }

  if (process.env.ATOM3D_ATOM_DRAG === '1') {
    const dragInput='document.querySelector("#edit-drag")';
    const editor='document.querySelector("#edit-controls")';
    const selection='document.querySelector("#selection").textContent';
    const picker='document.querySelector("#edit-position").value';
    const undo='document.querySelector("#edit-undo").disabled';
    const editable='!'+editor+'.disabled && !'+dragInput+'.disabled';
    const preview=state('dragPreview')+'==="true"';
    const scene=canvas;
    const rect=()=>js(`(()=>{const e=${scene},r=e.getBoundingClientRect();
      return {x:Math.round(r.left+r.width/2),y:Math.round(r.top+r.height/2),w:r.width,h:r.height,
        left:r.left,top:r.top,width:e.width,height:e.height};})()`);
    const movie=(type,x,y,buttons)=>send('Input.dispatchMouseEvent',{
      type,x,y,buttons,button:'left',...(type==='mouseMoved'?{}:{clickCount:1}),
    });
    const settle=()=>js('new Promise(ok=>requestAnimationFrame(()=>requestAnimationFrame(()=>ok(true))))');
    const enable=async()=>{
      await poll(editable);
      await js(`document.querySelector("#editor").open=true;if(!${dragInput}.checked)${dragInput}.click()`);
      await settle();
      await sleep(100);
    };
    const readPosition=async()=>String(await js(picker)).split(/\s+/).map(Number);
    const draft=join(root,'drag-origin.xyz');
    const another=join(root,'drag-switch.xyz');
    const original=[2.5,-3.125,1.25];
    await writeFile(draft,'1\ndrag origin\nAu 2.5 -3.125 1.25\n');
    await writeFile(another,'1\ndrag switch\nAu 2.5 -3.125 1.25\n');
    await js(`(()=>{
      const send=Worker.prototype.postMessage, edits=[];
      window.atomDragProbe={edits, pointer:null};
      ${scene}.addEventListener('pointerdown',e=>atomDragProbe.pointer=e.pointerId);
      Worker.prototype.postMessage=function(packet,...rest){
        if(packet.kind==='edit') edits.push({command:packet.command,row:packet.row,
           replace:packet.replace,values:Array.from(packet.values??[])});
        return send.call(this,packet,...rest);
      };
      atomDragProbe.restore=()=>{Worker.prototype.postMessage=send;};
    })()`);
    const begin = async () => {
      await settle(); // cancellation invalidates picking until a fresh frame submits
      await sleep(120);
      const p=await rect();
      await movie('mousePressed',p.x,p.y,1);
      await settle();
      return p;
    };
    const move = async (p,dx=27,dy=-14) => {
      await movie('mouseMoved',p.x+dx,p.y+dy,1);
      await poll(preview);
    };
    const release = (p,dx=27,dy=-14) => movie('mouseReleased',p.x+dx,p.y+dy,0);
    const editCount=()=>js('atomDragProbe.edits.length');
    const paint=async()=>{
      await sleep(110);
      const r=await rect();
      return (await send('Page.captureScreenshot',{format:'png',captureBeyondViewport:false,
        clip:{x:r.x-110,y:r.y-90,width:220,height:180,scale:1}})).data;
    };
    await choose(draft);
    await poll('document.querySelector("#structure").textContent.includes("drag-origin.xyz")');
    await enable();

    // User input moves the draw slot but does not commit any Worker edit.
    const checkPixels=process.env.ATOM3D_DRAG_PIXELS==='1';
    let originalImage=null;
    if (checkPixels) {
      const base=await begin();
      await release(base,0,0);
      await settle();
      originalImage=await paint();
    }
    let q=await begin();
    const sampleSequence=(await metrics()).snapshotSequence;
    await move(q);
    assert.equal(await editCount(),0);
    assert.deepEqual(await readPosition(),original,'preview changed canonical coordinates');
    assert.equal((await metrics()).snapshotSequence,sampleSequence,'preview requested a new model snapshot');
    if(checkPixels) assert.notEqual(await paint(),originalImage,'preview did not move any rendered pixels');
    await send('Input.dispatchKeyEvent',{type:'keyDown',key:'Escape',code:'Escape'});
    await send('Input.dispatchKeyEvent',{type:'keyUp',key:'Escape',code:'Escape'});
    await poll('!'+state('dragPreview'));
    await release(q);
    assert.equal(await editCount(),0);
    assert.equal(await js(undo),true);
    if(checkPixels) assert.equal(await paint(),originalImage,'Escape did not restore the original pixels');

    q=await begin(); await move(q);
    await js(`(()=>{const id=atomDragProbe.pointer;
      ${scene}.dispatchEvent(new PointerEvent('pointercancel',{pointerId:id+12}));})()`);
    assert.equal((await metrics()).dragPreview,'true','another pointer cancelled the captured gesture');
    await js(`${scene}.dispatchEvent(new PointerEvent('pointercancel',{pointerId:atomDragProbe.pointer}))`);
    await poll('!'+state('dragPreview'));
    await release(q);
    assert.equal(await editCount(),0);
    assert.deepEqual(await readPosition(),original);
    q=await begin(); await move(q);
    await send('Input.dispatchMouseEvent',{type:'mouseWheel',x:q.x,y:q.y,deltaX:0,deltaY:-90});
    await poll('!'+state('dragPreview'));
    await release(q);
    assert.equal(await editCount(),0,'camera change allowed commit');
    await js('document.querySelector("#reset").click()'); await settle();

    q=await begin(); await move(q);
    await js(`${scene}.style.height=(${scene}.getBoundingClientRect().height-8)+"px"`);
    await poll('!'+state('dragPreview'));
    await release(q);
    assert.equal(await editCount(),0,'viewport change allowed commit');
    await js(`${scene}.style.removeProperty("height")`); await settle();

    q=await begin(); await move(q);
    await choose(another);
    await poll('document.querySelector("#structure").textContent.includes("drag-switch.xyz") && '+editable);
    await release(q);
    assert.equal(await editCount(),0,'file change allowed commit');
    assert.equal(await js(dragInput+'.checked'),false,'editing mode carried to a different file');
    await enable();

    const expected = (p,dx,dy,origin,scale) => {
      const aspect=p.width/p.height, h=1.1/Math.min(1,aspect), w=h*aspect;
      const x=dx*2*w/(p.w*scale), y=-dy*2*h/(p.h*scale);
      const cy=Math.cos(-.42),sy=Math.sin(-.42),cp=Math.cos(.32),sp=Math.sin(.32);
      return [origin[0]+cy*x+sy*sp*y, origin[1]+cp*y, origin[2]+sy*x-cy*sp*y];
    };
    const match = (a,b,tol=0.000002) => a.every((x,i)=>Math.abs(x-b[i])<tol);
    q=await begin();
    await move(q,16,9);
    await move(q,42,-28);
    assert.equal(await editCount(),0);
    await release(q,42,-28);
    await poll('atomDragProbe.edits.length===1 && '+editable+' && '+selection+'.includes("Au")');
    const changed=await readPosition();
    assert.ok(match(changed,expected(q,42,-28,original,1.8)),JSON.stringify(changed));
    const first=await js('atomDragProbe.edits[0]');
    assert.equal(first.command,'row');
    assert.equal(first.row,0);
    assert.equal(first.replace,'','drag attempted to alter element');
    assert.ok(match(first.values,changed));
    await js('document.querySelector("#edit-undo").click()');
    await poll(editable+' && '+selection+'.includes("2.5000, -3.1250, 1.2500")');
    assert.equal(await js(undo),true,'drag introduced more than one history event');
    assert.deepEqual(await readPosition(),original);
    await js('document.querySelector("#edit-redo").click()');
    await poll(editable+' && !'+undo);
    assert.ok(match(await readPosition(),changed));
    await send('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:root});
    const exported = async name=>{
      const file=join(root,name); const until=Date.now()+12000;
      while(Date.now()<until){
        try{return await readFile(file,'utf8');}
        catch(e){if(e.code!=='ENOENT')throw e;}
        await sleep(50);
      }
      throw Error('drag export did not finish: '+name);
    };
    await js('document.querySelector("#edit-export").click()');
    const xyz=(await exported('drag-switch-edited.xyz')).trim().split('\n');
    assert.deepEqual(xyz.slice(0,2),['1','drag switch']);
    assert.equal(xyz[2].split(' ')[0],'Au');
    assert.ok(match(xyz[2].split(' ').slice(1).map(Number),changed));

    const ext=join(root,'drag-charge.extxyz');
    const header='Lattice="4 0 0 0 4 0 0 0 4" pbc="T F T" Properties=label:S:1:id:I:1:species:S:1:pos:R:3:formal_charge:I:1';
    const preserved='label-1 9007199254740993 Au ';
    await writeFile(ext,'1\r\n'+header+'\r\n'+preserved+'2 2 2 0');
    await choose(ext);
    await poll('document.querySelector("#structure").textContent.includes("drag-charge.extxyz") && '+editable);
    assert.equal(await js('document.querySelector("#edit-element").disabled'),true);
    await enable(); q=await begin();
    await move(q,24,11);
    await release(q,24,11);
    await poll('atomDragProbe.edits.length===4 && '+editable+' && '+selection+'.includes("文件 ID 9007199254740993")');
    const changedExt=await readPosition();
    assert.ok(match(changedExt,expected(q,24,11,[2,2,2],1.8/Math.hypot(4,4,4))),JSON.stringify(changedExt));
    await js('document.querySelector("#edit-export").click()');
    const extOut=await exported('drag-charge-edited.extxyz');
    const prefix='1\r\n'+header+'\r\n'+preserved;
    assert.ok(extOut.startsWith(prefix) && extOut.endsWith(' 0'),'ExtXYZ metadata, charge or newline shape changed');
    assert.ok(match(extOut.slice(prefix.length,-2).split(' ').map(Number),changedExt));
    // After deletion, the O record has stable ID/row key 2 but draw slot 1.
    const compacted=join(root,'drag-compacted.xyz');
    await writeFile(compacted,'3\ncompacted topology\nC 0 0 0\nN 1 0 0\nO 2 0 0\n');
    await choose(compacted);
    await poll('document.querySelector("#structure").textContent.includes("drag-compacted.xyz") && '+editable);
    await settle();
    let c=await rect();
    await movie('mousePressed',c.x,c.y,1); await movie('mouseReleased',c.x,c.y,0);
    await poll(selection+'.includes("原子 #2 · N")');
    await js('document.querySelector("#edit-delete").click()');
    await poll(state('importDeclared')+' === "2" && '+editable);
    await enable();
    c=await rect();
    const h=1.1/Math.min(1,c.width/c.height),w=h*c.width/c.height;
    c.x=Math.round(c.left+c.w/2+Math.cos(-.42)*.9*c.w/(2*w));
    c.y=Math.round(c.top+c.h/2-Math.sin(.32)*Math.sin(-.42)*.9*c.h/(2*h));
    await movie('mousePressed',c.x,c.y,1);
    await move(c,18,13);
    await release(c,18,13);
    await poll('atomDragProbe.edits.length===6 && '+editable+' && '+selection+'.includes("原子 #3 · O")');
    assert.equal(await js('atomDragProbe.edits[5].row'),2,'used compacted draw slot in place of original stable ID');
    assert.ok(match(await readPosition(),expected(c,18,13,[2,0,0],.9)));
    await js('document.querySelector("#edit-undo").click()');
    await poll(editable+' && '+selection+'.includes("2.0000, 0.0000, 0.0000")');
    assert.equal((await metrics()).importDeclared,'2','undo of move also undid deletion');
    await js('document.querySelector("#edit-export").click()');
    assert.equal(await exported('drag-compacted-edited.xyz'),'2\ncompacted topology\nC 0e0 0e0 0e0\nO 2e0 0e0 0e0\n');
    await js('atomDragProbe.restore()');
    await choose(single);
    await poll('document.querySelector("#structure").textContent.includes("exact-one.xyz") && '+editable);
    q=await rect(); await movie('mousePressed',q.x,q.y,1); await movie('mouseReleased',q.x,q.y,0);
    await poll(selection+'.includes("2.5000, -3.1250, 1.2500")');
    console.log('Atom drag: live GPU-only preview, Escape/pointer/camera/viewport/file cancellation, single edit, undo/redo, precise XYZ and charged ExtXYZ exports verified.');
  }

  if (process.env.ATOM3D_EDITOR === '1') {
    const el = id => 'document.getElementById(' + JSON.stringify(id) + ')';
    const set = (id, value) => js(el(id)+'.value='+JSON.stringify(value));
    const click = id => js(el(id)+'.click()');
    const editable = '!' + el('edit-controls') + '.disabled';
    const editorStatus = el('edit-status')+'.textContent';
    const contains = (target, value) => target+'.includes('+JSON.stringify(value)+')';
    await poll(editable);
    await js(el('editor')+'.open=true');
    await set('edit-element', 'Si');
    await set('edit-position', '2.6 -3.125 1.25');
    await click('edit-apply');
    await poll(contains(el('selection')+'.textContent','Si · (2.6000'));
    await click('edit-undo');
    await poll(contains(el('selection')+'.textContent','Au · (2.5000'));
    await click('edit-redo');
    await poll(contains(el('selection')+'.textContent','Si · (2.6000'));
    await set('edit-position', 'NaN 0 0');
    await click('edit-apply');
    await poll(contains(editorStatus,'请输入三个有效坐标'));
    await set('edit-position', '1000000000001 0 0');
    await click('edit-apply');
    await poll(contains(editorStatus,'未修改任何原子'));
    await send('Browser.setDownloadBehavior', {behavior:'allow',downloadPath:root});
    await click('edit-export');
    const downloaded = async filename => {
      const path = join(root, filename);
      const until = Date.now()+12000;
      while (Date.now()<until) {
        try { return [path,await readFile(path,'utf8')]; } catch(e) {
          if (e.code !== 'ENOENT') throw e;
        }
        await sleep(50);
      }
      throw new Error('XYZ download did not finish: '+filename+' '+await js(editorStatus));
    };
    const [exported, output] = await downloaded('exact-one-edited.xyz');
    assert.equal(output,'1\nsmoke\nSi 2.6e0 -3.125e0 1.25e0\n');
    await choose(exported);
    await poll(contains(el('structure')+'.textContent','exact-one-edited.xyz')+' && '+editable);

    const topology = join(root, 'topology.xyz');
    await writeFile(topology, '1\nadd-delete\nSi 2.6 -3.125 1.25\n');
    await choose(topology);
    await poll(contains(el('structure')+'.textContent','topology.xyz')+' && '+editable);
    await set('edit-element', 'N');
    await set('edit-position', '2.8 -3.125 1.25');
    await click('edit-add');
    await poll(state('importParsed')+' === "2" && '+editable);
    const center = await js('(()=>{let r=' + canvas + '.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})()');
    await send('Input.dispatchMouseEvent', { type:'mousePressed', ...center, button:'left', clickCount:1 });
    await send('Input.dispatchMouseEvent', { type:'mouseReleased', ...center, button:'left', clickCount:1 });
    await poll(contains(el('selection')+'.textContent', '原子 #1 · Si'));
    await click('edit-delete');
    await poll(state('importParsed')+' === "1" && '+editable);
    await poll(contains(el('selection')+'.textContent', '未选中'));
    await click('edit-undo');
    await poll(state('importParsed')+' === "2" && '+editable);
    await click('edit-redo');
    await poll(state('importParsed')+' === "1" && '+editable);
    await set('edit-match', 'N');
    await click('edit-batch-delete');
    await poll(contains(editorStatus,'至少保留一个原子')+' && '+editable);
    await click('edit-export');
    const [topologyOut, topologyText] = await downloaded('topology-edited.xyz');
    assert.equal(topologyText, '1\nadd-delete\nN 2.8e0 -3.125e0 1.25e0\n');
    await choose(topologyOut);
    await poll(contains(el('structure')+'.textContent','topology-edited.xyz')+' && '+editable);

    const editBonds = join(root, 'edit-bonds.xyz');
    await writeFile(editBonds, '2\nC-H\nC 0 0 0\nH 1.09 0 0\n');
    await choose(editBonds);
    await poll(contains(el('structure')+'.textContent','edit-bonds.xyz')+' && '+editable);
    if (!await js(el('bonds')+'.checked')) await click('bonds');
    await poll(state('bondCount')+' === "1"');
    await set('edit-match', 'H');
    await click('edit-batch-delete');
    await poll(state('bondCount')+' === "0" && '+editable);
    await click('edit-undo');
    await poll(state('bondCount')+' === "1" && '+editable);
    await click('edit-export');
    await downloaded('edit-bonds-edited.xyz');
    await click('bonds');
    await poll('!'+state('bondCount'));

    const batch = join(root, 'batch.xyz');
    const count = 100000;
    await writeFile(batch, count+'\n材料批量测试\nHe 0 0 0\n'+
      Array.from({length:count-1},(_,i)=>'H '+(i%100)+' '+(Math.floor(i/100)%100)+' '+Math.floor(i/10000)+'\n').join(''));
    await choose(batch);
    await poll(contains(el('structure')+'.textContent','batch.xyz')+' && '+editable, 25000);
    await set('edit-match','H');
    await set('edit-replace','C');
    await set('edit-offset','0.25 -0.5 1');
    await click('edit-batch');
    // The edit status can update before the Worker sends the refreshed snapshot.
    await poll(contains(editorStatus,'99999 个源原子')+' && '+editable+' && !'+el('edit-undo')+'.disabled');
    await click('edit-undo');
    await poll('!'+el('edit-redo')+'.disabled && '+editable);
    await click('edit-redo');
    await poll(el('edit-redo')+'.disabled && '+editable);
    await click('edit-export');
    const [batchOut, batchText] = await downloaded('batch-edited.xyz');
    const rows = batchText.trimEnd().split('\n');
    assert.equal(rows.length, count+2);
    assert.equal(rows[1], '材料批量测试');
    assert.equal(rows[2], 'He 0e0 0e0 0e0');
    assert.equal(rows[3], 'C 2.5e-1 -5e-1 1e0');
    assert.equal(rows.at(-1), 'C 9.825e1 9.85e1 1e1');
    await choose(batchOut);
    await poll(contains(el('structure')+'.textContent','batch-edited.xyz')+' && '+editable, 25000);
    assert.equal((await metrics()).importParsed, String(count));

    await set('edit-element','Au');
    await set('edit-position','0 0 0');
    await click('edit-add');
    await poll(contains(editorStatus,'已达到 10 万原子')+' && '+editable);
    await set('edit-match', 'C');
    await click('edit-batch-delete');
    await poll(state('importParsed')+' === "1" && '+editable);
    await click('edit-undo');
    await poll(state('importParsed')+' === "100000" && '+editable);
    await click('edit-redo');
    await poll(state('importParsed')+' === "1" && '+editable);
    await click('edit-export');
    const [batchDeleted, batchDeletedText] = await downloaded('batch-edited-edited.xyz');
    assert.equal(batchDeletedText,'1\n材料批量测试\nHe 0e0 0e0 0e0\n');
    await choose(batchDeleted);
    await poll(contains(el('structure')+'.textContent','batch-edited-edited.xyz')+' && '+editable);

    const tooLarge = join(root, 'read-only.xyz');
    await writeFile(tooLarge, '100001\nreadonly\n'+'H 0 0 0\n'.repeat(100001));
    await choose(tooLarge);
    await poll(contains(el('structure')+'.textContent','read-only.xyz')+' && '+state('importState')+' === "complete"', 25000);
    assert.equal(await js(el('edit-controls')+'.disabled'),true);
    console.log('XYZ editor: picked atom, atomic validation, 99,999-row batch update/deletion, add/delete, atomic final-row guard, undo/redo, native download and reopen, caps passed.');
  }

  if (process.env.ATOM3D_EXTXYZ === '1') {
    const structure = '1\r\nLattice="2 0 0 1 3 0 -1 1 4" pbc="T F T" Properties=id:I:1:forces:R:3:species:S:1:pos:R:3:active:L:1:note:S:1 energy=-1.7\r\n9007199254740993 1 2 3 Fe 1 2 2 T 初始';
    const ext = join(root, 'skew.extxyz');
    await writeFile(ext, structure);
    await choose(ext);
    await poll(state('importState') + ' === "complete" && ' + state('importFirstPreviewMs'));
    assert.match(await js('document.querySelector("#structure").textContent'), /晶胞 · PBC \[T, F, T\]/);
    const selected = await js('(()=>{let r=' + canvas + '.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})()');
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', ...selected, button: 'left', clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', ...selected, button: 'left', clickCount: 1 });
    await poll('document.querySelector("#selection").textContent.includes("9007199254740993")');
    assert.match(await js('document.querySelector("#selection").textContent'), /Fe · \(1.0000, 2.0000, 2.0000\)/);
    const raw = await js(`new Promise((resolve, reject) => {
      const worker = new Worker('./xyz-worker.js', {type:'module'});
      worker.onmessage = ({data}) => {
        if (data.kind === 'progress' && data.done) worker.postMessage({kind:'source-row', row:0});
        if (data.kind === 'source-row') { worker.terminate(); resolve(data.text); }
        if (data.kind === 'error') { worker.terminate(); reject(new Error(data.error)); }
      };
      worker.postMessage({kind:'open', extended:true, file:new File([${JSON.stringify(structure)}], 'skew.extxyz')});
    })`);
    assert.equal(raw, structure.split('\n').at(-1));
    const badExt = join(root, 'duplicate.extxyz');
    await writeFile(badExt, '2\nProperties=id:I:1:species:S:1:pos:R:3\n7 H 0 0 0\n7 H 1 1 1');
    await choose(badExt);
    await poll(state('importState') + ' === "error"');
    assert.match(await js('document.querySelector("#status").textContent'), /id 7 重复/);
    assert.match(await js('document.querySelector("#structure").textContent'), /skew.extxyz/);
    await choose(single);
    await poll(state('importState') + ' === "complete" && ' + state('importFirstPreviewMs'));
    console.log('ExtXYZ: skewed cell, explicit PBC, full-width source ID, original extra columns and duplicate rejection verified.');
  }

  if (process.env.ATOM3D_EXT_EDIT_FIXTURE) {
    const fixture = resolve(process.env.ATOM3D_EXT_EDIT_FIXTURE);
    const output = process.env.ATOM3D_EXT_EDIT_OUTPUT;
    const original = (await readFile(fixture, 'utf8')).replace(/\r?\n/g, '\r\n').trimEnd();
    const source = join(root, 'alloy.extxyz');
    await writeFile(source, original);
    await choose(source);
    const editable = '!document.querySelector("#edit-controls").disabled';
    await poll('document.querySelector("#structure").textContent.includes("alloy.extxyz") && '+editable);
    assert(await js('document.querySelector("#edit-element").disabled && document.querySelector("#edit-add").hidden && document.querySelector("#edit-batch-group").hidden'));
    await js('document.querySelector("#editor").open=true');
    // Project fixture row 2 independently from the known default fit bounds and camera angles.
    const node = await js('(()=>{const r='+canvas+'.getBoundingClientRect();return {left:r.left,top:r.top,w:r.width,h:r.height};})()');
    const min=[-.5,0,0], max=[5.25,5.75,6], ni=[1.25,2.5,3.75];
    const scale=1.8/Math.hypot(...max.map((v,k)=>v-min[k]));
    const [nx,ny,nz]=ni.map((v,k)=>(v-(min[k]+max[k])/2)*scale);
    const yaw=-.42,pitch=.32;
    const vx=Math.cos(yaw)*nx+Math.sin(yaw)*nz;
    const vz=-Math.sin(yaw)*nx+Math.cos(yaw)*nz;
    const vy=Math.cos(pitch)*ny-Math.sin(pitch)*vz;
    const aspect=node.w/node.h, hh=1.1/Math.min(aspect,1);
    const at={x:node.left+(1+vx/(hh*aspect))*node.w/2,y:node.top+(1-vy/hh)*node.h/2};
    await send('Input.dispatchMouseEvent', {type:'mousePressed', ...at, button:'left', clickCount:1});
    await send('Input.dispatchMouseEvent', {type:'mouseReleased', ...at, button:'left', clickCount:1});
    const selection = 'document.querySelector("#selection").textContent';
    await poll(selection+'.includes("9007199254740993")');
    await js('document.querySelector("#edit-position").value="1.125 2.25 3.375"; document.querySelector("#edit-apply").click()');
    await poll(selection+'.includes("Ni · (1.1250, 2.2500, 3.3750)") && '+editable);
    await js('document.querySelector("#edit-undo").click()');
    await poll(selection+'.includes("Ni · (1.2500, 2.5000, 3.7500)") && '+editable);
    await js('document.querySelector("#edit-redo").click()');
    await poll(selection+'.includes("Ni · (1.1250, 2.2500, 3.3750)") && '+editable);
    await send('Browser.setDownloadBehavior', {behavior:'allow',downloadPath:root});
    await js('document.querySelector("#edit-export").click()');
    const download = join(root, 'alloy-edited.extxyz');
    const until = Date.now()+12000;
    let edited;
    while (Date.now()<until) {
      try { edited=await readFile(download,'utf8'); break; } catch(e) {
        if (e.code !== 'ENOENT') throw e;
      }
      await sleep(50);
    }
    assert.equal(edited, original.replace('Ni 1.25 2.5 3.75','Ni 1.125e0 2.25e0 3.375e0'));
    if (output) await writeFile(resolve(output), edited, {flag:'wx'});
    await choose(download);
    await poll('document.querySelector("#structure").textContent.includes("alloy-edited.extxyz") && '+editable);
    assert.match(await js('document.querySelector("#structure").textContent'), /晶胞 · PBC \[T, F, T\]/);

    const splitFile = '513\r\nProperties=label:S:1:pos:R:3:species:S:1\r\n' +
      'untouched 00 -0 0e0 C\r\n'.repeat(512) + 'last 1 0 0 C\r\n\r\n';
    const splitExport = await js(`new Promise((ok, bad) => {
      const worker = new Worker('./xyz-worker.js', {type:'module'});
      let phase = 0;
      const done = (callback, value) => { worker.terminate(); callback(value); };
      worker.onmessage = async ({data}) => {
        if (data.kind === 'error' || data.kind === 'edit-error') {
          if (phase === 1 && data.kind === 'edit-error') {
            phase = 2; worker.postMessage({kind:'edit', command:'row', row:512, filter:'',replace:'Si',values:new Float64Array([2,0,0])});
          } else { done(bad, new Error(data.error)); }
        } else if (data.kind === 'progress' && data.done) {
          if (data.editMode !== 2) return done(bad, new Error('mode'));
          phase = 1; worker.postMessage({kind:'edit', command:'delete-row', row:0, filter:'',replace:'',values:new Float64Array(3)});
        } else if (data.kind === 'edit-result') {
          if (phase !== 2 || data.changed !== 1 || data.count !== 513) return done(bad, new Error('edit result'));
          worker.postMessage({kind:'export-xyz'});
        } else if (data.kind === 'xyz-export') {
          done(ok, await data.blob.text());
        }
      };
      worker.postMessage({kind:'open', extended:true,file:new File([${JSON.stringify(splitFile)}],'split.extxyz')});
    })`);
    assert.equal(splitExport, splitFile.replace('last 1 0 0 C', 'last 2e0 0 0 Si'));

    const results = join(root, 'results.extxyz');
    await writeFile(results, '1\nProperties=species:S:1:pos:R:3:REF_forces:R:3 DFT_energy=-2\nH 0 0 0 1 2 3\n');
    await choose(results);
    await poll('document.querySelector("#edit-status").textContent.includes("当前只读")');
    assert.equal(await js('document.querySelector("#edit-controls").disabled'),true);
    await choose(single);
    await poll('document.querySelector("#structure").textContent.includes("exact-one.xyz") && '+editable);
    console.log('ExtXYZ edit: selected exact i64 row, undo/redo, native export with only three tokens changed (CRLF/no final newline), reopen and original-results guard passed.');
  }

  if (process.env.ATOM3D_DENSITY_FILE || process.env.ATOM3D_DENSITY_SAMPLE === '1') {
    const is = name => canvas+'.dataset.density'+name;
    const density = async label => {
      beginRss();
      await poll(is('State')+' === "ready" && '+is('Grid')+' === "60x60x60"',90000);
      const start=await metrics();
      assert.equal(start.densityIntegral, '8.000000');
      assert.equal(Number(start.densityIso),0.2);
      assert.ok(+start.densityTriangles>1000);
      await js(`(()=>{const slider=document.querySelector('#density-slider');
        for (const n of [.21,.33,.14,.38]) {slider.value=n;slider.dispatchEvent(new Event('input'));}})()`);
      await poll(is('State')+' === "ready" && Number('+is('Iso')+') === 0.38');
      const second=await metrics();
      assert.ok(+second.densityTriangles>1000);
      assert.notEqual(start.densityTriangles,second.densityTriangles);
      const capture = async () => {
        if (!process.env.ATOM3D_DENSITY_PIXELS) return undefined;
        await sleep(150);
        const clip=await js('(()=>{const r='+canvas+'.getBoundingClientRect(); return {x:Math.ceil(r.left),y:Math.ceil(r.top),width:Math.floor(r.width)-2,height:Math.floor(r.height)-2,scale:1}})()');
        return Buffer.from((await send('Page.captureScreenshot',{format:'png',clip,captureBeyondViewport:true})).data,'base64');
      };
      if (process.env.ATOM3D_DENSITY_PIXELS) {
        await js(`(()=>{const x=document.querySelector('#density-opacity');x.value='58';x.dispatchEvent(new Event('input'));})()`);
        await js(`(()=>{const el=document.querySelector('#density-iso');el.value=.2;el.dispatchEvent(new Event('change'));})()`);
        await poll(is('State')+' === "ready" && Number('+is('Iso')+') === 0.2');
        const rect=await js('(()=>{const r='+canvas+'.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})()');
        await send('Input.dispatchMouseEvent',{type:'mouseWheel',...rect,deltaX:0,deltaY:-220});
        let last;
        for(const [angle,[dx,dy]] of [[0,0],[117,52],[-42,86],[92,-105],[-114,34],[59,-48]].entries()){
          const {x,y}=rect;
          if(angle){
            await send('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',buttons:1,clickCount:1,x,y});
            await send('Input.dispatchMouseEvent',{type:'mouseMoved',button:'left',buttons:1,x:x+dx,y:y+dy});
            await send('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',buttons:0,clickCount:1,x:x+dx,y:y+dy});
          }
          const pic=await capture();
          if(last) assert.notDeepEqual(last,pic,'rotation did not change density pixels');
          await writeFile(join(process.env.ATOM3D_DENSITY_PIXELS,label+'-angle-'+angle+'.png'),pic);
          last=pic;
        }
        densityVisual = {angles:6,isovalue:0.2,opacity:58};
        await js(`(()=>{const el=document.querySelector('#density-iso');el.value=.38;el.dispatchEvent(new Event('change'));})()`);
        await poll(is('State')+' === "ready" && Number('+is('Iso')+') === 0.38');
      }
      await js(`(()=>{const x=document.querySelector('#density-opacity');x.value='100';x.dispatchEvent(new Event('input'));})()`);
      const surface=await capture();
      await js(`document.querySelector('#density-visible').click()`);
      await poll(is('Visible')+' === "false"');
      assert.equal((await metrics()).densityTriangles,second.densityTriangles);
      const hidden=await capture();
      if (surface && hidden) {
        await writeFile(join(process.env.ATOM3D_DENSITY_PIXELS,label+'-density.png'),surface);
        await writeFile(join(process.env.ATOM3D_DENSITY_PIXELS,label+'-hidden.png'),hidden);
        assert.notDeepEqual(surface,hidden,'density visibility did not change canvas pixels');
        if (process.env.ATOM3D_DENSITY_RACE === '1') {
          await js(`(()=>{document.querySelector('#density-visible').click();
            const x=document.querySelector('#density-opacity');x.value='0';x.dispatchEvent(new Event('input'));})()`);
          assert.deepEqual(await capture(),hidden,'zero alpha did not hide the density pixels');
          await js(`(()=>{const x=document.querySelector('#density-opacity');x.value='100';
            x.dispatchEvent(new Event('input'));document.querySelector('#density-visible').click();})()`);
        }
      }
      await js(`document.querySelector('#density-visible').click()`);
      const measured={label,grid:start.densityGrid,integral:start.densityIntegral,
        baseline:{iso:0.2,triangles:+start.densityTriangles,ms:+start.densityMs,uploadMs:+start.densityUploadMs},
        final:{iso:.38,triangles:+second.densityTriangles,ms:+second.densityMs,uploadMs:+second.densityUploadMs},pixels:!!surface};
      densityTimings.push(measured);
      console.log(JSON.stringify({density:measured}));
      await finishRss('density-'+label);
    };
    if (process.env.ATOM3D_DENSITY_FILE) {
      await choose(resolve(process.env.ATOM3D_DENSITY_FILE),'#density-file');
      await density('local');
    }
    if (process.env.ATOM3D_DENSITY_SAMPLE === '1') {
      await js(`document.querySelector('#density-sample').click()`);
      await density('static');
    }
    if (process.env.ATOM3D_DENSITY_RACE === '1') {
      const localFile = resolve(process.env.ATOM3D_DENSITY_FILE);
      await js(`(()=>{
        const Original = window.Worker, replayed = new WeakSet(), entries = [], workers = [];
        window.densityRace = {entries, workers, restore() { window.Worker=Original; }, replay(worker, data) {
          const event=new MessageEvent('message',{data}); replayed.add(event); worker.dispatchEvent(event);
        }};
        window.Worker = class extends Original {
          constructor(url, options) {
            super(url,options);
            if (!String(url).endsWith('density-worker.js')) return;
            workers.push(this);
            this.addEventListener('message', event => {
              if (!replayed.has(event) && event.data.kind === 'surface') {
                entries.push(event.data); event.stopImmediatePropagation();
              }
            });
          }
        };
      })()`);
      await choose(localFile,'#density-file');
      await poll('densityRace.entries.length === 1');
      await js('document.querySelector("#demo").click()');
      await poll('!'+is('State'));
      await choose(localFile,'#density-file');
      await poll('densityRace.entries.length === 2');
      assert.equal(await js(`(()=>{
        const {entries,workers,replay}=densityRace;
        const [old,current]=entries;
        replay(workers[1],old);
        replay(workers[1],{...current,iso:.38});
        const c=document.querySelector('#scene').dataset;
        return c.densityState==='computing' && !c.densityTriangles;
      })()`),true,'reopened density accepted an obsolete owner or threshold');
      await js(`(()=>{document.querySelector('#density-visible').click();
        densityRace.replay(densityRace.workers[1],densityRace.entries[1]);})()`);
      await poll(is('State')+' === "ready" && '+is('Visible')+' === "false" && Number('+is('Iso')+') === .2');
      await js(`(()=>{const el=document.querySelector('#density-slider');
        for(const v of [.28,.32,.38]){el.value=v;el.dispatchEvent(new Event('input'));}})()`);
      await poll('densityRace.entries.length === 3');
      await js('densityRace.replay(densityRace.workers[1],densityRace.entries[2])');
      await poll('densityRace.entries.length === 4');
      await js('densityRace.replay(densityRace.workers[1],densityRace.entries[3])');
      await poll(is('State')+' === "ready" && '+is('Visible')+' === "false" && Number('+is('Iso')+') === .38');
      await js(`(()=>{const {entries,workers,replay}=densityRace;
        replay(workers[1],{...entries[1],kind:'surface-error',error:'obsolete failure'});})()`);
      assert.equal((await metrics()).densityState,'ready');
      await js('document.querySelector("#demo").click()');
      await poll('!'+is('State'));
      await js('densityRace.restore()');
      console.log('Density: obsolete document/threshold and late error rejected; latest revision applied while hidden across close/reopen.');
    }
    const analytic = await js(`new Promise((ok,bad)=>{
      const worker=new Worker('./density-worker.js',{type:'module'});
      worker.onerror=e=>bad(Error(e.message));
      const source=['Skew','1.0','4 0 0','1 5 0','0.5 0.25 3','Si','1','Direct','0.375 0.5 0.5','','4 3 2',...Array(6).fill('0 60 120 180')].join('\\n')+'\\n';
      worker.onmessage=({data})=>{
        if (data.kind.endsWith('error')) { worker.terminate(); return bad(Error(data.error)); }
        if (data.kind==='ready') {
          if (String(data.dims)!=='4,3,2' || String(data.statistics)!=='0,3,90') {
            worker.terminate(); return bad(Error('analytic grid, unit or integral mismatch'));
          }
          worker.postMessage({kind:'surface',iso:1.5,seq:1,frame:new Float64Array([0,0,0,1])});
        } else if(data.kind==='surface'){
          const points=[], normals=[];
          for(const i of new Set(data.indices)){
            const [x,y,z]=data.positions.subarray(3*i,3*i+3);
            const w=z/3, v=(y-.25*w)/5;
            points.push((x-v-.5*w)/4);
            normals.push([...data.normals.subarray(3*i,3*i+3)]);
          }
          worker.terminate(); ok({points,normals});
        }
      };
      worker.postMessage({kind:'open',file:new File([source],'CHGCAR')});
    })`);
    assert.ok(analytic.points.some(x=>Math.abs(x-.375)<1e-5) && analytic.points.some(x=>Math.abs(x-.875)<1e-5));
    const [cx,cy,cz]=[15,-3,-2.25];
    for (let k=0;k<analytic.points.length;k++) {
      const [x,y,z]=analytic.normals[k], f=analytic.points[k];
      assert.ok(Math.min(Math.abs(f-.375),Math.abs(f-.875))<1e-5);
      const dot=(x*cx+y*cy+z*cz)/Math.hypot(cx,cy,cz);
      assert.ok((f<.5 ? -dot : dot)>.99999, 'incorrect physical normal in skew cell');
    }
    const malformed=join(root,'short-CHGCAR');
    await writeFile(malformed,'Si\n1\n');
    await choose(malformed,'#density-file');
    await poll(is('State')+' === "error"');
    await choose(single);
    await poll(state('importState')+' === "complete" && '+state('importFirstPreviewMs'));
    assert.ok(!(await metrics()).densityState,'density state leaked into new structure');
  }

  if (process.env.ATOM3D_COMPOSITION === '1') {
    const omitInference = process.env.ATOM3D_OMIT_BOND_INFERENCE === '1';
    const omitDensity = process.env.ATOM3D_OMIT_CHARGE_DENSITY === '1';
    const fixture = name => join(dist, 'samples', name);
    assert.deepEqual(await js(`(async()=>{
      const m=await import('./pkg/structure.js');
      const d=await import('./pkg/density.js').catch(()=>({}));
      const e=id=>!!document.getElementById(id);
      return [typeof m.BondSnapshot==='function', typeof d.DensityVolume==='function',
        e('bond-inference'),e('bond-mode'),e('density-panel'),e('density-file'),e('density-pick-mode')];
    })()`),[!omitInference,!omitDensity,!omitInference,!omitInference,!omitDensity,!omitDensity,!omitDensity]);
    if (omitDensity) {
      assert(!services.some(url=>url.endsWith('/density-worker.js')),'omitted provider constructed its Worker');
      assert.equal(await js(`fetch('./density-worker.js').then(r=>r.status)`),404);
    }
    const show='document.querySelector("#bonds")';
    await choose(fixture('ethene.sdf'));
    await poll(state('bondSource')+' === "file" && '+state('bondDouble')+' === "1"');
    assert.equal((await metrics()).bondExplicit,'true');
    await js(show+'.click()');
    await poll('!'+state('bondCount')+' && '+state('bondSource')+' === "file"');
    await js(show+'.click()');
    await poll(state('bondDouble')+' === "1"');
    await choose(fixture('benzene.sdf'));
    await poll(state('bondExplicit')+' === "true" && '+state('bondAromatic')+' === "6"');
    await choose(fixture('no-explicit-bonds.sdf'));
    await poll(state('bondExplicit')+' === "true" && '+state('bondCount')+' === "0"');
    assert.equal((await metrics()).bondInstanceBytes,'0');

    if (omitInference) {
      await js(`(()=>{
        const Original=window.Worker, calls=[];
        window.compositionProbe={calls, restore(){window.Worker=Original;}};
        window.Worker=class extends Original{
          postMessage(packet,...rest){
            if(packet?.kind==='view')calls.push(packet.bonds);
            return super.postMessage(packet,...rest);
          }
        };
      })()`);
    }
    await choose(fixture('ethene.xyz'));
    await poll(state('importState')+' === "complete" && '+state('importFirstPreviewMs'));
    if (omitInference) {
      assert.equal((await metrics()).bondSource,'none');
      assert.equal(await js(show+'.disabled && !'+show+'.checked'),true);
      await js(show+'.dispatchEvent(new Event("change"))');
      await choose(fixture('bonds-two-frames.xyz'),'#trajectory-file');
      await poll(state('trajectoryState')+' === "ready" && '+state('trajectoryFrame')+' === "0"');
      await js(`(()=>{const e=document.querySelector("#trajectory-slider");e.value="1";e.dispatchEvent(new Event("input"));})()`);
      await poll(state('trajectoryState')+' === "ready" && '+state('trajectoryFrame')+' === "1"');
      const packets=await js('compositionProbe.restore(); compositionProbe.calls');
      assert(packets.length >= 3 && packets.every(v=>v===false),'omitted inference requested Worker computation');
      assert.equal((await metrics()).bondCount,undefined);
    } else {
      await js(`if (!${show}.checked) ${show}.click()`);
      await poll(state('bondExplicit')+' === "false" && '+state('bondDouble')+' === "1"');
    }
    if (await js(show+'.checked')) await js(show+'.click()');
    await choose(single);
    await poll(state('importState')+' === "complete" && '+state('importDeclared')+' === "1" && '+state('importFirstPreviewMs'));
    console.log(JSON.stringify({composition:{omitInference,omitDensity,explicitOrdersAndEmpty:true}}));
  }

  if (process.env.ATOM3D_FEATURE_REGISTRY === '1') {
    assert.ok(process.env.ATOM3D_DENSITY_FILE, 'Registry test requires a real CHGCAR fixture');
    const fixture=name=>join(dist,'samples',name);
    const show='document.querySelector("#bonds")';
    const infer='document.querySelector("#bond-inference")';
    const pick='document.querySelector("#density-pick-mode")';
    await choose(fixture('ethene.xyz'));
    await poll(state('importState')+' === "complete" && '+state('bondSource')+' === "inferable"');
    await js('if ('+infer+'.checked) '+infer+'.click()');
    await choose(fixture('ethene.sdf'));
    await poll(state('bondSource')+' === "file" && '+state('bondDouble')+' === "1"');
    await choose(resolve(process.env.ATOM3D_DENSITY_FILE),'#density-file');
    await poll(state('densityState')+' === "ready" && '+state('bondSource')+' === "unavailable"');
    assert.equal((await metrics()).bondCount,undefined,'file topology leaked into volume');
    assert.equal(await js(show+'.disabled && '+infer+'.disabled'),true);
    await js(pick+'.click()');
    assert.equal(await js(pick+'.checked'),true);
    await choose(fixture('no-explicit-bonds.sdf'));
    await poll(state('bondSource')+' === "file" && '+state('bondExplicit')+' === "true" && '+state('bondCount')+' === "0"');
    assert.equal((await metrics()).densityState,undefined,'volume leaked into next file');
    assert.equal(await js(pick+'.disabled && !'+pick+'.checked && !'+infer+'.checked'),true);
    await choose(fixture('ethene.xyz'));
    await poll(state('importState')+' === "complete" && '+state('bondSource')+' === "inferable"');
    assert.equal(await js('!'+infer+'.disabled && !'+infer+'.checked'),true,'document reset changed the saved inference preference');
    await js('if (!'+show+'.checked) '+show+'.click();'+infer+'.click()');
    await poll(state('bondExplicit')+' === "false" && '+state('bondDouble')+' === "1"');
    const originalCif = fileURLToPath(new URL('../tests/fixtures/cif-shifted-inversion.cif', import.meta.url));
    const shiftedCif = join(root, 'cif-partial-occupancy.cif');
    await writeFile(shiftedCif, (await readFile(originalCif,'utf8')).replace('C1 C 0.25 0 0 1','C1 C 0.25 0 0 0.5'));
    const mode = 'document.querySelector("#bond-mode")';
    const waitForCifBondRestriction = async () => {
      await poll(state('bondSource')+' === "cif-unsupported" && '+show+'.disabled && !'+show+'.checked && '+infer+'.disabled && '+mode+'.disabled');
      assert.match(await js('document.querySelector("#bond-status").textContent'), /暂不显示 CIF 成键/);
      assert.equal((await metrics()).bondCount, undefined, 'previous document bonds leaked into CIF');
    };
    await choose(shiftedCif);
    await poll(state('importState')+' === "complete" && '+state('importDrawn')+' === "1"');
    await waitForCifBondRestriction();
    const invalid = join(root,'registry-malformed.xyz');
    await writeFile(invalid, '2\nbroken replacement\nnot an atom\n');
    await choose(invalid);
    await poll(state('importState')+' === "error" && document.querySelector("#structure").textContent.includes("cif-partial-occupancy.cif")');
    await waitForCifBondRestriction();
    await choose(fixture('ethene.xyz'));
    await poll(state('importState')+' === "complete" && '+state('bondSource')+' === "inferable" && '+state('bondDouble')+' === "1"');
    assert.equal(await js('!'+show+'.disabled && '+show+'.checked && !'+infer+'.disabled && '+infer+'.checked'), true);
    console.log('Registry: file topology → density → empty topology → molecular inference → CIF restriction/rollback → molecular inference restored.');
  }

  if (process.env.ATOM3D_SYMMETRY_INPUT === '1') {
    const result = await js(String.raw`(async () => {
      const worker = new Worker('./xyz-worker.js', {type:'module'});
      const call = data => new Promise((resolve,reject) => {
        const timer = setTimeout(() => reject(new Error('symmetry-input timeout')), 10000);
        worker.onmessage = e => { clearTimeout(timer); resolve(e.data); };
        worker.onerror = e => { clearTimeout(timer); reject(new Error(e.message)); };
        worker.postMessage(data);
      });
      const fixture = [
        'data_orbit','_cell_length_a 4','_cell_length_b 4','_cell_length_c 6',
        '_cell_angle_alpha 90','_cell_angle_beta 90','_cell_angle_gamma 90',
        'loop_','_space_group_symop_operation_xyz',"'x,y,z'","'-x,-y,-z'",
        'loop_','_atom_site_label','_atom_site_type_symbol','_atom_site_fract_x',
        '_atom_site_fract_y','_atom_site_fract_z','Fe1 Fe2+ .25 0 .25','Fe2 Fe3+ 0 .25 .25','',
      ].join('\n');
      const file = new File([fixture], 'symmetry-input.cif');
      try {
        const opened = await call({kind:'cif',file,cifEditProtocol:1});
        const request = (requestId,cifRevision) => call({kind:'cif-symmetry-input',requestId,cifRevision});
        const initial = await request(1,opened.cifRevision);
        const repeated = await call({kind:'cif-change',command:'repeats',requestId:2,cifRevision:opened.cifRevision,values:[2,1,1]});
        const stale = await request(3,opened.cifRevision);
        const afterRepeat = await request(4,repeated.cifRevision);
        const edited = await call({kind:'cif-change',command:'apply',requestId:5,cifRevision:repeated.cifRevision,values:[8,4,6,90,90,90],keepCartesian:true});
        const afterEdit = await request(6,edited.cifRevision);
        return {opened,initial,repeated,stale,afterRepeat,edited,afterEdit,unchanged:(await file.text())===fixture};
      } finally { worker.terminate(); }
    })()`);
    assert.equal(result.opened.declared, 4);
    assert.equal(result.repeated.declared, 8);
    assert.equal(result.initial.kind, 'cif-symmetry-input-ready');
    assert.equal(result.stale.kind, 'cif-symmetry-input-error');
    assert.equal(result.stale.requestId, 3);
    assert.equal(result.stale.cifRevision, result.repeated.cifRevision);
    assert.equal(result.afterRepeat.cell, result.initial.cell, 'display repeats must not change solver input');
    assert.equal(result.afterEdit.cifRevision, result.edited.cifRevision);
    assert.equal(result.afterEdit.kind, 'cif-symmetry-input-ready');
    const initial = JSON.parse(result.initial.cell);
    const current = JSON.parse(result.afterEdit.cell);
    assert.deepEqual(initial.numbers, [1,1,2,2]);
    assert.deepEqual(current.numbers, initial.numbers);
    assert.equal(initial.lattice.basis[0], 4);
    assert.equal(current.lattice.basis[0], 8);
    current.positions.forEach(([x,y,z],i) => {
      assert.ok(Math.abs(x * 2 - initial.positions[i][0]) < 1e-12);
      assert.ok(Math.abs(y - initial.positions[i][1]) < 1e-12);
      assert.ok(Math.abs(z - initial.positions[i][2]) < 1e-12);
    });
    assert.equal(result.unchanged, true);
    assert(!services.some(url => /(?:moyo|symmetry-worker)/.test(url)), 'solver must not load for raw input');
    console.log('Symmetry input: real CIF Worker, whole base geometry, typed classes, PBC repeat invariance, edit/revision and source preservation.');
  }

  if (process.env.ATOM3D_STANDARD_UI === '1') {
    const el = id => 'document.getElementById('+JSON.stringify(id)+')';
    const primitive=el('standard-primitive'), conventional=el('standard-conventional');
    const save=el('standard-save'), cancel=el('symmetry-cancel'), status=el('symmetry-status');
    const label=el('structure'), tolerance=el('symmetry-tolerance');
    if (process.env.ATOM3D_STANDARD_NARROW==='1') {
      await send('Emulation.setDeviceMetricsOverride',{width:390,height:844,deviceScaleFactor:1,mobile:false});
    }
    await js(`(()=> {
      const Original=window.Worker;
      window.standardProbe={solvers:0, stop:0, delay:0};
      window.Worker=class extends Original {
        constructor(url,...args) {
          super(url,...args);
          this.solver=String(url).endsWith('/symmetry-worker.js');
          if(this.solver) window.standardProbe.solvers++;
          else this.addEventListener("message", ({data})=>{if(data.kind==="cif-standard-error") window.standardProbe.error=data.error;});
        }
        postMessage(...args) {
          if (!this.solver || !window.standardProbe.delay) return super.postMessage(...args);
          this.delayTimer=setTimeout(()=>super.postMessage(...args),window.standardProbe.delay);
        }
        terminate() {
          clearTimeout(this.delayTimer);
          if(this.solver) window.standardProbe.stop++;
          super.terminate();
        }
      };
    })()`);
    const original=join(root,'typed-standard-source.cif');
    const fixture=[
      'data_copy_input','_cell_length_a 4','_cell_length_b 4','_cell_length_c 4',
      '_cell_angle_alpha 90','_cell_angle_beta 90','_cell_angle_gamma 90',
      '_space_group_IT_number 1','loop_','_atom_site_label','_atom_site_type_symbol',
      '_atom_site_fract_x','_atom_site_fract_y','_atom_site_fract_z',
      'Fe1 Fe2+ 0 0 0','Fe2 Fe2+ .501 .5 .5','',
    ].join('\n');
    await writeFile(original,fixture);
    await choose(original);
    await poll('!'+primitive+'.disabled && '+state('importDrawn')+' === "2" && '+label+'.textContent.includes("typed-standard-source")');
    await js(el('lattice-panel')+'.open=true;'+tolerance+'.value="0.01"');
    assert.equal(await js('window.standardProbe.solvers'),0);
    assert(!services.some(url=>/(?:moyo|symmetry-worker)/.test(url)));
    assert.equal(await js(save+'.disabled'),true);
    if (process.env.ATOM3D_STANDARD_NARROW==='1') {
      assert.equal(await js('document.documentElement.scrollWidth <= innerWidth'),true);
    }
    const snapshot=(await metrics()).snapshotSequence;
    await send('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:root});
    const saveCopy=async (action,mode,sites,volume)=>{
      await js(action+'.click()');
      await poll('!'+save+'.disabled && '+status+'.textContent.includes("'+sites+' 位点")').catch(async error=>{
        throw Error(error.message+' / '+await js(status+'.textContent')+' / '+JSON.stringify(await js('window.standardProbe')));
      });
      const summary=await js(status+'.textContent');
      assert.ok(summary.includes('64.000 → '+volume+' Å³'),summary);
      assert.equal((await metrics()).snapshotSequence,snapshot,'derived output should not replace display geometry');
      assert.equal(await readFile(original,'utf8'),fixture);
      await js(save+'.click()');
      for(let i=0;i<100;i++) {
        const name=(await readdir(root)).find(x=>x.startsWith('atom-3d-standard-'+mode+'-')&&x.endsWith('.cif'));
        if(name) {
          const file=join(root,name),content=await readFile(file,'utf8');
          assert.match(content,/Refined (primitive|conventional) copy/);
          assert.match(content,/_space_group_IT_number 1/);
          assert.match(content,/Fe2\+/);
          assert.equal(content.split('\n').filter(x=>/^Fe\d+ Fe2\+ /.test(x)).length,sites);
          return file;
        }
        await sleep(50);
      }
      throw Error('standardized CIF was not downloaded: '+mode);
    };
    const p=await saveCopy(primitive,'primitive',1,'32.000');
    const c=await saveCopy(conventional,'conventional',2,'64.000');
    await js('window.standardProbe.delay=2500;'+primitive+'.click()');
    await poll('window.standardProbe.solvers===3 && !'+cancel+'.disabled && '+save+'.disabled');
    await js(cancel+'.click()');
    await poll(status+'.textContent.includes("已取消准备") && '+save+'.disabled && window.standardProbe.stop===3');
    await js(conventional+'.click()');
    await poll('window.standardProbe.solvers===4 && !'+cancel+'.disabled');
    await choose(p);
    await poll(state('importDrawn')+' === "1" && '+label+'.textContent.includes("atom-3d-standard-primitive")');
    assert.equal(await js(save+'.disabled && window.standardProbe.stop===4'),true);
    await choose(c);
    await poll(state('importDrawn')+' === "2" && '+label+'.textContent.includes("atom-3d-standard-conventional")');
    assert.equal(await js(save+'.disabled'),true);
    assert.equal(await readFile(original,'utf8'),fixture);
    assert.equal((await readdir(root)).filter(x=>x.startsWith('atom-3d-standard-') && x.endsWith('.cif')).length,2);
    await choose(single);
    await poll(state('importDrawn')+' === "1" && '+label+'.textContent.includes("exact-one.xyz")');
    console.log('Standard-copy UI: real named primitive and conventional downloads, reopen, source unchanged, cancel and replacement invalidation.');
  }

  if(process.env.ATOM3D_INTERFACE_UI==='1'){
    const el=id=>'document.getElementById('+JSON.stringify(id)+')';
    const dialog=el('interface-dialog'), search=el('interface-search'), prep=el('interface-prepare'), save=el('interface-save'), status=el('interface-status'), select=el('interface-candidate');
    const narrow=process.env.ATOM3D_INTERFACE_NARROW==='1';
    if(narrow)await send('Emulation.setDeviceMetricsOverride',{width:390,height:844,deviceScaleFactor:1,mobile:false});
    assert(!services.some(url=>/interface-worker|pkg\/interface/.test(url)),'interface assets must not load during startup');
    await js(`(()=>{
      const Native=window.Worker;
      window.interfaceProbe={created:0,stopped:0,delay:0,loads:0,searches:0};
      window.Worker=class extends Native{
        constructor(url,...args){super(url,...args);this.isInterface=String(url).endsWith('interface-worker.js');if(this.isInterface)interfaceProbe.created++;}
        postMessage(packet,...rest){
          if(this.isInterface){
            if(packet.kind==='interface-load')interfaceProbe.loads++;
            if(packet.kind==='interface-search'){
              interfaceProbe.searches++;
              if(interfaceProbe.delay){this.timer=setTimeout(()=>super.postMessage(packet,...rest),interfaceProbe.delay);return;}
            }
          }
          return super.postMessage(packet,...rest);
        }
        terminate(){if(this.isInterface){clearTimeout(this.timer);interfaceProbe.stopped++;}super.terminate();}
      };
    })()`);
    const sFile=join(root,'interface-substrate.extxyz'), fFile=join(root,'interface-film.extxyz'), badFile=join(root,'interface-bad.extxyz');
    const sText='2\nLattice="1 0 0 0 1 0 .4 .3 8" Properties=species:S:1:pos:R:3:id:I:1:oxidation_state:I:1 pbc="T T F"\nFe .125 .375 1 2147483648 2\nO .5 .25 2 9007199254740993 -2\n';
    const fText='2\nLattice="1 0 0 .3333333333333333 1 0 .4 .3 8" Properties=species:S:1:pos:R:3:oxidation_state:I:1 pbc="T T F"\nFe .21 .375 2 2\nO .7 .125 4 -2\n';
    await writeFile(sFile,sText);await writeFile(fFile,fText);await writeFile(badFile,fText.replace('T T F','T T T'));
    const source=(await metrics()).snapshotSequence;
    const sourceLabel=await js(el('structure')+'.textContent');
    const selectedLabel=await js(el('selection')+'.textContent');
    const open=async()=>{await js(el('open-menu')+'.showPopover();'+el('interface-open')+'.click()');await poll(dialog+'.open');};
    await open();
    assert.equal(await js('interfaceProbe.created'),0,'opening UI must not start calculator');
    await js(search+'.click()');
    await poll(status+'.textContent.includes("请选择有效")');
    assert.equal(await js('document.activeElement.id'),'interface-substrate');
    await choose(sFile,'#interface-substrate');await choose(fFile,'#interface-film');
    const set=(name,value)=>js(el(name)+'.value='+JSON.stringify(String(value))+';'+el(name)+'.dispatchEvent(new Event("input",{bubbles:true}))');
    await set('interface-det',2);await set('interface-strain',0);
    await js(search+'.click()');
    await poll(status+'.textContent.includes("检查了") && '+select+'.disabled && '+save+'.disabled');
    assert.equal(await js('interfaceProbe.loads'),1);
    await set('interface-det',3);
    await js(search+'.click()');
    await poll('!'+select+'.disabled && !'+prep+'.disabled && '+el('interface-summary')+'.textContent.includes("12 位点")');
    assert.equal(await js('interfaceProbe.loads'),1,'same local inputs should reuse loaded slab session');
    assert.match(await js(el('interface-summary')+'.textContent'),/主应变 [+-]0\.000% \/ [+-]0\.000%/);
    if(narrow){
      assert.equal(await js('document.documentElement.scrollWidth<=innerWidth'),true);
      const g=await js(`(()=>{const e=document.getElementById('interface-dialog');return [e.getBoundingClientRect().width,e.scrollWidth,e.clientWidth]})()`);
      assert.ok(g[0]<390&&g[1]<=g[2]+1,JSON.stringify(g));
    }
    const count=await js(select+'.options.length');
    if(count>1){
      const old=await js(select+'.value');
      await js(select+'.focus()');
      await send('Input.dispatchKeyEvent',{type:'keyDown',key:'ArrowDown',code:'ArrowDown',windowsVirtualKeyCode:40});
      await send('Input.dispatchKeyEvent',{type:'keyUp',key:'ArrowDown',code:'ArrowDown',windowsVirtualKeyCode:40});
      await send('Input.dispatchKeyEvent',{type:'keyDown',key:'Enter',code:'Enter',text:'\r',unmodifiedText:'\r',windowsVirtualKeyCode:13});
      await send('Input.dispatchKeyEvent',{type:'keyUp',key:'Enter',code:'Enter',windowsVirtualKeyCode:13});
      await poll(select+'.value!=='+JSON.stringify(old)).catch(async error=>{throw Error(error.message+' / '+JSON.stringify(await js('({value:'+select+'.value,focus:document.activeElement.id,count:'+select+'.options.length})')));});
    }
    await set('interface-gap',0);
    await js(prep+'.click()');
    await poll(status+'.textContent.includes("0.1 至 1000") && '+save+'.disabled');
    assert.equal(await js('document.activeElement.id'),'interface-gap');
    await set('interface-gap',2.5);
    await js(prep+'.click()');
    await poll('!'+save+'.disabled && '+status+'.textContent.includes("已准备 12 位点")');
    if(!narrow)assert.equal((await metrics()).snapshotSequence,source);
    assert.equal(await js(el('structure')+'.textContent'),sourceLabel);
    assert.equal(await js(el('selection')+'.textContent'),selectedLabel);
    if(process.env.ATOM3D_INTERFACE_SCREENSHOT){
      const {data}=await send('Page.captureScreenshot',{format:'png'});
      await writeFile(process.env.ATOM3D_INTERFACE_SCREENSHOT,Buffer.from(data,'base64'));
    }
    await send('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:root});
    await js(save+'.click()');
    let out;
    for(let i=0;i<100;i++){
      const file=(await readdir(root)).find(x=>x.startsWith('atom-3d-interface-')&&x.endsWith('.extxyz'));
      if(file){out=join(root,file);break;}await sleep(50);
    }
    assert.ok(out,'interface output did not download');
    const downloaded=await readFile(out,'utf8');
    assert.match(downloaded,/pbc="T T F"/);
    assert.match(downloaded,/source_id_decimal:S:1/);
    assert.ok(downloaded.includes('substrate 0 T 2147483648 F'));
    assert.ok(downloaded.includes('substrate 1 T 9007199254740993 F'));
    assert.ok(downloaded.includes('film 0 F 0 F'));
    assert.equal(downloaded.trimEnd().split('\n').length,14);
    if(process.env.ATOM3D_INTERFACE_ASE_OUTPUT){
      await writeFile(resolve(process.env.ATOM3D_INTERFACE_ASE_OUTPUT),downloaded,{flag:'wx'});
    }
    assert.equal(await readFile(sFile,'utf8'),sText);assert.equal(await readFile(fFile,'utf8'),fText);
    await set('interface-gap',3);assert.equal(await js(save+'.disabled'),true);
    await choose(badFile,'#interface-film');await js(search+'.click()');
    await poll(status+'.textContent.includes("PBC T T F") && '+save+'.disabled');
    await choose(fFile,'#interface-film');
    await js('interfaceProbe.delay=2500;'+search+'.click()');
    await poll('interfaceProbe.searches>=3 && !'+el('interface-cancel')+'.disabled');
    await js(el('interface-cancel')+'.click()');
    await poll(status+'.textContent.includes("已取消") && '+save+'.disabled');
    await js('interfaceProbe.delay=0;'+search+'.click()');
    await poll('!'+prep+'.disabled');
    await js(el('interface-close')+'.click()');
    await poll('!'+dialog+'.open && '+save+'.disabled');
    await choose(out);
    await poll(state('importDrawn')+' === "12" && '+el('structure')+'.textContent.includes("atom-3d-interface")');
    await choose(single);await poll(state('importDrawn')+' === "1"');
    console.log('Interface UI: lazy Rust panel and worker, two input files, no match/retry, actual named ExtXYZ download/reopen, input unchanged and cancel.');
  }

  if (process.env.ATOM3D_INTERFACE_WORKER === '1') {
    if(process.env.ATOM3D_INTERFACE_UI!=='1') assert(!services.some(url=>/interface-worker|pkg\/interface/.test(url)),'interface assets must not load at startup');
    const result=await js(String.raw`(async()=>{
      const repetitions=`+(process.env.ATOM3D_INTERFACE_BENCH==='1'?7:1)+String.raw`;
      const owned=[];
      const start=name=>{const w=new Worker('./'+name,{type:'module'});owned.push(w);return w;};
      const call=(w,data,accept=()=>true)=>new Promise((resolve,reject)=>{
        const timer=setTimeout(()=>reject(Error('interface timeout '+data.kind)),12000);
        w.onmessage=({data:reply})=>{if(reply.kind==='error'||accept(reply)){clearTimeout(timer);resolve(reply);}};
        w.onerror=()=>{clearTimeout(timer);reject(Error('interface Worker load failed'));};
        w.postMessage(data);
      });
      const substrateText='2\nLattice="1 0 0 0 1 0 .4 .3 8" Properties=species:S:1:pos:R:3:id:I:1:cif_type:S:1:source_image:I:1:source_site:I:1:source_operation:I:1:bulk_translation:I:3:oxidation_state:I:1 pbc="T T F" atom3d_slab_padding=5 atom3d_slab_nuclear_gap=7\nFe .125 .375 1 9223372036854775805 Fe2+ 1 2 3 -1 0 0 2\nO .5 .25 2 -72 O2- 4 5 6 0 1 0 -2\n';
      const filmText='2\nLattice="1 0 0 .3333333333333333 1 0 .4 .3 8" Properties=species:S:1:pos:R:3:oxidation_state:I:1 pbc="T T F"\nFe .21 .375 2 2\nO .7 .125 4 -2\n';
      const substrate=new File([substrateText],'substrate.extxyz'),film=new File([filmText],'film.extxyz');
      try{
        const w=start('interface-worker.js');
        const opened=await call(w,{kind:'interface-load',revision:1,requestId:1,substrate,film});
        const search=(id,maxDeterminant,maxStrain)=>call(w,{kind:'interface-search',revision:1,requestId:id,maxDeterminant,maxStrain});
        const cap2=await search(2,2,0.);
        const cap3=await search(3,3,0.);
        const best=cap3.report.candidates[0];
        const staleSearch=await call(w,{kind:'interface-prepare',revision:1,requestId:4,searchId:2,candidateId:0,gap:2.5,padding:10});
        const prepare=await call(w,{kind:'interface-prepare',revision:1,requestId:5,searchId:3,candidateId:best.id,gap:2.5,padding:10});
        if(prepare.kind!=='interface-ready')throw Error(prepare.error);
        const output=await prepare.blob.text();
        const reader=start('xyz-worker.js');let metadata;
        const reopened=await call(reader,{kind:'open',file:new File([prepare.blob],'interface.extxyz'),extended:true},reply=>{
          if(reply.metadata)metadata={pbc:[...reply.metadata.pbc],lattice:[...reply.metadata.lattice],hasIds:reply.metadata.hasIds};
          return reply.kind==='progress'&&reply.done;
        });
        const rows=[];
        for(let row=0;row<reopened.parsed;row++)rows.push((await call(reader,{kind:'source-row',row})).text.trim());
        let wide;const timings=[];
        for(let i=0;i<repetitions;i++){
          const begin=performance.now();
          wide=await search(20+i,16,.25);
          timings.push(performance.now()-begin);
        }
        const searchMs=timings[0];
        const badFile=new File([filmText.replace('T T F','T T T')],'invalid.extxyz');
        const bad=await call(w,{kind:'interface-load',revision:2,requestId:7,substrate,film:badFile});
        const stale=await call(w,{kind:'interface-prepare',revision:1,requestId:8,searchId:3,candidateId:best.id,gap:2.5,padding:10});
        return {opened,cap2,cap3,staleSearch,prepare:prepare.report,blobBytes:prepare.blob.size,output,metadata,rows,wide:wide.report,searchMs,timings,bad,stale,
          preserved:(await substrate.text())===substrateText&&(await film.text())===filmText};
      }finally{owned.forEach(w=>w.terminate());}
    })()`);
    assert.equal(result.opened.kind,'interface-loaded');
    assert.equal(result.opened.substrateSites,2);
    assert.equal(result.opened.filmSites,2);
    assert.equal(result.cap2.report.candidates.length,0);
    const best=result.cap3.report.candidates[0];
    assert.equal(best.substrateDeterminant,3);assert.equal(best.filmDeterminant,3);
    assert.equal(best.sites,12);
    assert.ok(best.strain.every(x=>Math.abs(x)<1e-9));
    assert.equal(result.cap3.report.strainSide,'film');
    assert.equal(result.prepare.sites,12);assert.equal(result.prepare.bytes,result.blobBytes);
    assert.equal(result.prepare.height,15.5);
    assert.deepEqual(result.metadata.pbc,[1,1,0]);assert.equal(result.metadata.hasIds,true);
    assert.deepEqual(result.rows,result.output.trimEnd().split('\n').slice(2));
    assert.equal(result.rows.length,12);
    assert.match(result.output,/source_id_decimal:S:1/);
    assert.ok(result.output.includes('substrate 0 T 9223372036854775805 T 1 2 3 -1 0 0'));
    assert.ok(result.output.includes('film 0 F 0 F 0 0 0 0 0 0'));
    assert.ok(result.wide.evaluated<=968000);
    assert.equal(result.staleSearch.kind,'interface-error');
    assert.equal(result.bad.kind,'interface-error');
    assert.equal(result.stale.kind,'interface-error');
    assert.equal(result.preserved,true);
    const signature=JSON.stringify(result.wide.candidates.map(c=>[c.substrateTransform,c.filmTransform,c.strain.map(x=>Math.round(x*1e10)),Math.round(c.rotationDegrees*1e8),c.sites]));
    console.log(JSON.stringify({interfaceWorker:{sites:12,cap2:0,cap3:3,wideEvaluated:result.wide.evaluated,searchRoundTripMs:result.searchMs,
      ...(process.env.ATOM3D_INTERFACE_BENCH==='1'?{timings:result.timings,signature:createHash('sha256').update(signature).digest('hex')}:{} )}}));
  }

  if (process.env.ATOM3D_SLAB_UI === '1') {
    const el=id=>'document.getElementById('+JSON.stringify(id)+')';
    const prep=el('slab-prepare'), save=el('slab-save'), cancel=el('slab-cancel'), status=el('slab-status');
    const h=el('slab-h'), cut=el('slab-cut'), nu=el('slab-nu'), nw=el('slab-nw');
    if(process.env.ATOM3D_SLAB_NARROW==='1') await send('Emulation.setDeviceMetricsOverride',{width:390,height:844,deviceScaleFactor:1,mobile:false});
    await js(`(()=>{
      const Native=window.Worker;
      window.slabProbe={delay:0,requests:0,replies:0};
      window.Worker=class extends Native{
        constructor(...args){super(...args);this.addEventListener('message',({data})=>{if(data.kind==='cif-slab-ready')slabProbe.replies++;});}
        postMessage(packet,...rest){
          if(packet.kind==='cif-slab-prepare'){
            slabProbe.requests++;
            if(slabProbe.delay){setTimeout(()=>super.postMessage(packet,...rest),slabProbe.delay);return;}
          }
          return super.postMessage(packet,...rest);
        }
      };
    })()`);
    const original=join(root,'skew-slab-ui.cif');
    const fixture=[
      'data_slab','_cell_length_a 4','_cell_length_b 4.47213595499958','_cell_length_c 6',
      '_cell_angle_alpha 90','_cell_angle_beta 90','_cell_angle_gamma 63.43494882292201',
      '_space_group_IT_number 1','loop_','_atom_site_label','_atom_site_type_symbol',
      '_atom_site_fract_x','_atom_site_fract_y','_atom_site_fract_z',
      'Fe1 Fe2+ .25 .125 .375','O1 O2- .75 .25 .125','',
    ].join('\n');
    await writeFile(original,fixture);
    await choose(original);
    await poll('!'+prep+'.disabled && '+state('importDrawn')+' === "2"');
    await js(el('lattice-panel')+'.open=true');
    const set=(node,value)=>js(node+'.value='+JSON.stringify(String(value))+';'+node+'.dispatchEvent(new Event("input",{bubbles:true}))');
    assert.equal(await js(save+'.disabled'),true);
    assert.equal(await js('slabProbe.requests'),0);
    if(process.env.ATOM3D_SLAB_NARROW==='1'){
      assert.equal(await js('document.documentElement.scrollWidth <= innerWidth'),true);
      const g=await js(`(()=>{const n=document.getElementById('slab-padding'),f=n.closest('fieldset');return {width:n.getBoundingClientRect().width,scroll:f.scrollWidth,client:f.clientWidth,over:[...f.querySelectorAll('*')].filter(e=>e.getBoundingClientRect().right>f.getBoundingClientRect().right+1).map(e=>[e.id,e.tagName,e.getBoundingClientRect().width])};})()`); assert.ok(g.width>0&&g.scroll<=g.client+1,JSON.stringify(g));
    }
    await set(h,0);
    await js(prep+'.click()');
    await poll(status+'.textContent.includes("不能同时为零") && '+save+'.disabled');
    assert.equal(await js('document.activeElement.id'),'slab-h');
    assert.equal(await js(h+'.getAttribute("aria-invalid")'),'true');
    await set(h,1);await set(cut,-.25);await set(nu,2);await set(nw,2);
    assert.equal(await js(h+'.hasAttribute("aria-invalid")'),false);
    const snapshot=(await metrics()).snapshotSequence;
    await js(prep+'.focus()');
    await send('Input.dispatchKeyEvent',{type:'keyDown',key:'Enter',code:'Enter',text:'\r',unmodifiedText:'\r',windowsVirtualKeyCode:13});
    await send('Input.dispatchKeyEvent',{type:'keyUp',key:'Enter',code:'Enter',windowsVirtualKeyCode:13,nativeVirtualKeyCode:13});
    await poll('!'+save+'.disabled && '+status+'.textContent.includes("8 位点")').catch(async error=>{throw Error(error.message+' / '+await js(status+'.textContent')+' / '+JSON.stringify(await js('({probe:slabProbe,focus:document.activeElement.id,disabled:document.getElementById("slab-prepare").disabled})')));});
    assert.match(await js(status+'.textContent'),/法向盒高 17\.155 Å · 核面间隙 11\.789 Å。法向非周期/);
    assert.equal((await metrics()).snapshotSequence,snapshot);
    if(process.env.ATOM3D_SLAB_SCREENSHOT){
      await js(el('slab-panel')+'.scrollIntoView({block:"center"})');
      const {data}=await send('Page.captureScreenshot',{format:'png'});
      await writeFile(process.env.ATOM3D_SLAB_SCREENSHOT,Buffer.from(data,'base64'));
    }
    await send('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:root});
    await js(save+'.click()');
    let path;
    for(let i=0;i<100;i++){
      const name=(await readdir(root)).find(n=>n.startsWith('atom-3d-slab-')&&n.endsWith('.extxyz'));
      if(name){path=join(root,name);break;}
      await sleep(50);
    }
    assert.ok(path,'slab copy was not downloaded');
    const data=await readFile(path,'utf8');
    assert.match(data,/pbc="T T F"/);
    assert.equal(data.trimEnd().split('\n').length,10);
    assert.equal(await readFile(original,'utf8'),fixture);
    await set(nu,100000);
    assert.equal(await js(save+'.disabled'),true);
    await js(prep+'.click()');
    await poll(status+'.textContent.includes("100000 个位点") && '+save+'.disabled');
    await set(nu,2);
    await js('slabProbe.delay=1500;'+prep+'.click()');
    await poll('!'+cancel+'.disabled');
    await js(cancel+'.click()');
    await poll(status+'.textContent.includes("已取消准备") && '+save+'.disabled');
    await js('slabProbe.delay=0;'+el('slab-periodic')+'.click();'+prep+'.click()');
    await poll('!'+save+'.disabled && '+status+'.textContent.includes("法向周期")');
    await poll('slabProbe.replies>=3');
    assert.match(await js(status+'.textContent'),/法向周期。$/);
    await js('slabProbe.delay=1500;'+prep+'.click()');
    await poll('!'+cancel+'.disabled');
    await choose(path);
    await poll(state('importDrawn')+' === "8" && '+el('structure')+'.textContent.includes("atom-3d-slab")');
    assert.equal(await js(save+'.disabled'),true);
    assert.equal(await readFile(original,'utf8'),fixture);
    await choose(single);
    await poll(state('importDrawn')+' === "1"');
    console.log("Slab UI: keyboard prepare, invalid/over-budget, real download/reopen, parameter/cancel/replacement stale-result guard.");
  }

  if (process.env.ATOM3D_SLAB_WORKER === '1') {
    const result = await js(String.raw`(async()=>{
      const owned=[];
      const start=()=>{const w=new Worker('./xyz-worker.js',{type:'module'});owned.push(w);return w;};
      const call=(w,data,accept=()=>true)=>new Promise((resolve,reject)=>{
        const timer=setTimeout(()=>reject(Error('slab Worker timeout: '+data.kind)),12000);
        w.onmessage=({data:reply})=>{if(reply.kind==='error'||accept(reply)){clearTimeout(timer);resolve(reply);}};
        w.onerror=()=>{clearTimeout(timer);reject(Error('slab Worker load failed'));};
        w.postMessage(data);
      });
      const fixture=[
        'data_slab','_cell_length_a 4','_cell_length_b 4.47213595499958','_cell_length_c 6',
        '_cell_angle_alpha 90','_cell_angle_beta 90','_cell_angle_gamma 63.43494882292201',
        '_space_group_IT_number 1','loop_','_atom_site_label','_atom_site_type_symbol',
        '_atom_site_fract_x','_atom_site_fract_y','_atom_site_fract_z','_atom_site_occupancy',
        'Fe1 Fe2+ .25 .125 .375 1','O1 O2- .75 .25 .125 1','Vac C .5 .5 .5 0','',
      ].join('\n');
      const source=new File([fixture],'skew.cif');
      try{
        const w=start(), opened=await call(w,{kind:'cif',file:source,cifEditProtocol:1});
        const rev=opened.cifRevision;
        const request={miller:[1,0,0],repeats:[2,1,2],termination:-.25,padding:10,normalPeriodic:false};
        const prepare=(id,revision,params)=>call(w,{kind:'cif-slab-prepare',requestId:id,cifRevision:revision,request:JSON.stringify(params)});
        const original=await call(w,{kind:'cif-symmetry-input',requestId:1,cifRevision:rev});
        const build=async(periodic,id,revision)=>{
          const p=await prepare(id,revision,{...request,normalPeriodic:periodic});
          if(p.kind!=='cif-slab-ready')throw Error(p.error||p.kind);
          const file=new File([p.blob],'slab.extxyz');
          const text=await file.text();
          const worker=start();
          let metadata;
          const opened=await call(worker,{kind:'open',file,extended:true},r=>{
            if(r.metadata) metadata={lattice:[...r.metadata.lattice],pbc:[...r.metadata.pbc],hasIds:r.metadata.hasIds};
            return r.kind==='progress'&&r.done;
          });
          const rows=[];
          for(let row=0;row<opened.parsed;row++){
            const reply=await call(worker,{kind:'source-row',row});
            rows.push(reply.text);
          }
          return {report:p.report,bytes:p.blob.size,text,metadata,rows,parsed:opened.parsed};
        };
        const nonperiodic=await build(false,2,rev), periodic=await build(true,3,rev);
        const bad=await prepare(4,rev,{...request,repeats:[100001,1,1]});
        const malformed=await prepare(5,rev,{...request,miller:[0,0,0]});
        const current=await call(w,{kind:'cif-symmetry-input',requestId:6,cifRevision:rev});
        const repeated=await call(w,{kind:'cif-change',command:'repeats',requestId:7,cifRevision:rev,values:[3,2,1]});
        const stale=await prepare(8,rev,request);
        const after=await build(false,9,repeated.cifRevision);
        return {nonperiodic,periodic,bad,malformed,stale,repeated:repeated.cifRevision,
          repeatInvariant:after.text===nonperiodic.text,inputPreserved:original.cell===current.cell,filePreserved:(await source.text())===fixture};
      }finally{owned.forEach(w=>w.terminate());}
    })()`);
    for(const [key,pbc] of [['nonperiodic',[1,1,0]],['periodic',[1,1,1]]]){
      const x=result[key];
      assert.equal(x.parsed,8);
      assert.deepEqual(x.metadata.pbc,pbc);
      assert.equal(x.metadata.hasIds,true);
      assert.equal(x.report.bytes,x.bytes);
      assert.equal(x.report.sites,8);
      assert.ok(Math.abs(x.report.projectedHeight-(16/Math.sqrt(5)+10))<1e-9);
      assert.ok(Math.abs(x.report.planeGap-(10+4/Math.sqrt(5)))<1e-9);
      const a=x.metadata.lattice;
      const n=[2/Math.sqrt(5),-1/Math.sqrt(5),0];
      assert.ok(Math.abs(a[6]-(8+10*n[0]))<1e-9);
      assert.ok(Math.abs(a[7]-10*n[1])<1e-9);
      assert.deepEqual(x.rows.map(row=>row.trim()),x.text.trimEnd().split('\n').slice(2));
      assert.deepEqual(x.rows.map(row=>row.trim().split(/\s+/)[5]),['Fe2+','Fe2+','Fe2+','Fe2+','O2-','O2-','O2-','O2-']);
      assert.deepEqual(x.rows.map(row=>Number(row.trim().split(/\s+/)[12])),[2,2,2,2,-2,-2,-2,-2]);
    }
    for(const k of ['bad','malformed','stale']) assert.equal(result[k].kind,'cif-slab-error');
    assert.equal(result.stale.cifRevision,result.repeated);
    assert.equal(result.repeatInvariant,true);
    assert.equal(result.inputPreserved,true);
    assert.equal(result.filePreserved,true);
    console.log('Slab Worker: actual ExtXYZ reopen, 8 rows, PBC, oxidation, tilted lattice, source/revision preserved.');
  }

  if (process.env.ATOM3D_STANDARD_COPY === '1') {
    const result = await js(String.raw`(async()=>{
      const make = name => new Worker('./'+name,{type:'module'});
      const owned=[];
      const start=name=>{const w=make(name);owned.push(w);return w;};
      const call=(w,data)=>new Promise((resolve,reject)=>{
        const timer=setTimeout(()=>reject(Error('standard copy Worker timeout: '+data.kind)),12000);
        w.onmessage=({data})=>{clearTimeout(timer);resolve(data);};
        w.onerror=()=>{clearTimeout(timer);reject(Error('standard copy Worker load failure'));};
        w.postMessage(data);
      });
      const fixture=[
        'data_perturbed_bcc','_cell_length_a 4','_cell_length_b 4','_cell_length_c 4',
        '_cell_angle_alpha 90','_cell_angle_beta 90','_cell_angle_gamma 90',
        '_space_group_IT_number 1','loop_','_atom_site_label','_atom_site_type_symbol',
        '_atom_site_fract_x','_atom_site_fract_y','_atom_site_fract_z',
        'Fe1 Fe2+ 0 0 0','Fe2 Fe2+ .501 .5 .5','',
      ].join('\n');
      const source=new File([fixture],'perturbed-bcc.cif');
      try {
        const structure=start('xyz-worker.js');
        const opened=await call(structure,{kind:'cif',file:source,cifEditProtocol:1});
        const cifRevision=opened.cifRevision;
        const input=await call(structure,{kind:'cif-symmetry-input',requestId:1,cifRevision});
        const build=async (mode,requestId)=>{
          const solution=await call(start('symmetry-worker.js'),{mode,requestId,cifRevision,tolerance:.01,cell:input.cell});
          if (solution.kind!=='symmetry-standard-result' || solution.requestId!==requestId) throw Error(JSON.stringify(solution));
          const prepared=await call(structure,{kind:'cif-standard-prepare',requestId,cifRevision,copy:solution.copy});
          if(prepared.kind!=='cif-standard-ready') throw Error(prepared.error);
          const report={...prepared.report,cif:await prepared.blob.text()};
          const reopened=await call(start('xyz-worker.js'),{kind:'cif',cifEditProtocol:1,
            file:new File([report.cif],'standard-'+mode+'.cif')});
          return {report,reopened:{parsed:reopened.parsed,summary:reopened.cifSummary},copy:solution.copy};
        };
        const primitive=await build('primitive',2);
        const conventional=await build('conventional',3);
        const forged=JSON.parse(primitive.copy);forged.cell.numbers[0]=99;
        const unknown=await call(structure,{kind:'cif-standard-prepare',requestId:4,cifRevision,copy:JSON.stringify(forged)});
        const noEditInput=await call(structure,{kind:'cif-symmetry-input',requestId:5,cifRevision});
        const repeated=await call(structure,{kind:'cif-change',command:'repeats',requestId:6,cifRevision,values:[2,1,1]});
        const stale=await call(structure,{kind:'cif-standard-prepare',requestId:7,cifRevision,copy:primitive.copy});
        return {primitive,conventional,unknown,stale,repeated:repeated.cifRevision,inputPreserved:noEditInput.cell===input.cell,filePreserved:(await source.text())===fixture};
      } finally { owned.forEach(w=>w.terminate()); }
    })()`);
    assert.equal(result.primitive.reopened.parsed,1);
    assert.equal(result.conventional.reopened.parsed,2);
    for (const [mode,volume] of [['primitive',32],['conventional',64]]) {
      const {report,reopened}=result[mode];
      assert.equal(report.kind,mode);
      assert.equal(report.number,229);
      assert.ok(Math.abs(report.derivedVolume-volume)<1e-8);
      assert.ok(Math.abs(report.volumeChangePerSitePercent)<1e-8);
      assert.match(report.cif,/Fe2\+/);
      assert.match(report.cif,/Lattice and positions may differ/);
      assert.match(reopened.summary,/文件声明 P 1/);
    }
    assert.equal(result.unknown.kind,'cif-standard-error');
    assert.match(result.unknown.error,/unknown chemistry class/);
    assert.equal(result.stale.kind,'cif-standard-error');
    assert.equal(result.stale.cifRevision,result.repeated);
    assert.equal(result.inputPreserved,true);
    assert.equal(result.filePreserved,true);
    console.log('Standard copies: real Moyo #229, primitive/conventional CIF reopen, chemistry, and stale/forged result refusal.');
  }

  if (process.env.ATOM3D_SYMMETRY === '1') {
    const narrow = process.env.ATOM3D_SYMMETRY_NARROW === '1';
    if (narrow) {
      await send('Emulation.setDeviceMetricsOverride', {width:390,height:844,deviceScaleFactor:1,mobile:false});
    }
    const probe = () => {
      const Native = window.Worker;
      window.symmetryProbe = {created:0, stopped:0, delay:0, fail:false};
      window.Worker = class extends Native {
        constructor(url, ...rest) {
          const solver = String(url).endsWith('/symmetry-worker.js');
          super(solver && window.symmetryProbe.fail ? './missing-symmetry-smoke.js' : url, ...rest);
          this.solver = solver;
          if (solver) window.symmetryProbe.created++;
        }
        postMessage(...args) {
          if (!this.solver || !window.symmetryProbe.delay) return super.postMessage(...args);
          this.timer = setTimeout(() => super.postMessage(...args), window.symmetryProbe.delay);
        }
        terminate() {
          clearTimeout(this.timer);
          if (this.solver) window.symmetryProbe.stopped++;
          super.terminate();
        }
      };
    };
    await js(`(${probe})()`);
    assert.equal(await js('window.symmetryProbe.created'), 0);
    assert(!services.some(url => /(?:moyo|symmetry-worker)/.test(url)), 'solver must not load at startup');
    const file = join(root,'bcc-symmetry.cif');
    const bcc = [
      'data_bcc','_cell_length_a 4','_cell_length_b 4','_cell_length_c 4',
      '_cell_angle_alpha 90','_cell_angle_beta 90','_cell_angle_gamma 90',
      '_space_group_IT_number 1','loop_','_atom_site_label','_atom_site_type_symbol',
      '_atom_site_fract_x','_atom_site_fract_y','_atom_site_fract_z',
      'Fe1 Fe 0 0 0','Fe2 Fe .5 .5 .5','',
    ].join('\n');
    await writeFile(file,bcc);
    await choose(file);
    const el = id => 'document.getElementById('+JSON.stringify(id)+')';
    const detect = el('symmetry-detect'), cancel = el('symmetry-cancel'), status = el('symmetry-status');
    const tolerance = el('symmetry-tolerance');
    const label = el('structure');
    await poll('!'+detect+'.disabled && '+label+'.textContent.includes("bcc-symmetry")');
    await js(el('lattice-panel')+'.open=true');
    assert.equal(await js('window.symmetryProbe.created'), 0);
    assert(!services.some(url => /(?:moyo|symmetry-worker)/.test(url)), 'ordinary CIF open must not fetch symmetry');
    await js(tolerance+'.value="0";'+detect+'.click()');
    assert.equal(await js(tolerance+'.getAttribute("aria-invalid")'), 'true');
    assert.equal(await js('window.symmetryProbe.created'), 0);
    await js(tolerance+'.value="0.001";'+detect+'.focus()');
    if (narrow) {
      assert.equal(await js('document.documentElement.scrollWidth <= innerWidth'), true);
    }
    assert.equal(await js('document.activeElement.id'), 'symmetry-detect');
    await send('Input.dispatchKeyEvent', {type:'keyDown',key:'Enter',code:'Enter',text:'\r',unmodifiedText:'\r',windowsVirtualKeyCode:13});
    await send('Input.dispatchKeyEvent', {type:'keyUp',key:'Enter',code:'Enter',windowsVirtualKeyCode:13});
    await poll(status+'.textContent.includes("#229")').catch(async error => {
      throw new Error(error.message + ' / ' + await js(status+'.textContent') + ' / ' + JSON.stringify(await js('window.symmetryProbe')));
    });
    assert.equal(await js('window.symmetryProbe.created'), 1);
    assert.equal(await js('window.symmetryProbe.stopped'), 1);
    const text = await js(status+'.textContent');
    assert.match(text, /推断.*#229.*0\.00100 Å/);
    assert.match(await js(label+'.textContent'), /P 1|#1|\b1\b/);
    assert.equal(await readFile(file,'utf8'), bcc);
    await js('window.symmetryProbe.delay=2500;'+detect+'.click()');
    await poll('window.symmetryProbe.created===2 && !'+cancel+'.disabled');
    await js(cancel+'.click()');
    await poll('window.symmetryProbe.stopped===2 && '+status+'.textContent.includes("已取消")');
    await js(detect+'.click()');
    await poll('window.symmetryProbe.created===3 && !'+cancel+'.disabled');
    await js(el('cif-a')+'.value="8";'+el('cif-apply')+'.click()');
    await poll('window.symmetryProbe.stopped===3 && !'+detect+'.disabled');
    assert.match(await js(status+'.textContent'), /尚未检测/);
    assert.equal(await js('window.symmetryProbe.created'), 3);
    await js('window.symmetryProbe.fail=true;window.symmetryProbe.delay=0;'+detect+'.click()');
    await poll(status+'.textContent.includes("加载失败") && !'+detect+'.disabled');
    assert.equal(await js('window.symmetryProbe.created'), 4);
    assert.match(await js(label+'.textContent'), /bcc-symmetry/);
    await js('window.symmetryProbe.fail=false;'+detect+'.click()');
    await poll(status+'.textContent.includes("推断：")');
    assert.doesNotMatch(await js(status+'.textContent'), /#229/);
    assert.equal(await readFile(file,'utf8'), bcc);
    // This test intentionally discards its synthetic cell edit, not a user file.
    const discardDraft = ({data}) => {
      const event = JSON.parse(data);
      if (event.method === 'Page.javascriptDialogOpening') {
        void send('Page.handleJavaScriptDialog', {
          accept: event.params.type === 'confirm' && event.params.message.includes('当前结构有未导出的编辑'),
        });
      }
    };
    socket.addEventListener('message', discardDraft);
    try {
      await choose(single);
      await poll(state('importDrawn')+' === "1" && '+label+'.textContent.includes("exact-one.xyz")');
    } finally { socket.removeEventListener('message', discardDraft); }
    console.log('Symmetry: explicit-only Worker, BCC #229, no file mutation, cancel, revision invalidation, load failure and retry.');
  }

  if (process.env.ATOM3D_CIF_CONTACTS === '1') {
    const fixture = join(root, 'periodic-seam.cif');
    const cif = [
      'data_bond_seam','_cell_length_a 20','_cell_length_b 10','_cell_length_c 10',
      '_cell_angle_alpha 90','_cell_angle_beta 90','_cell_angle_gamma 90',
      '_space_group_IT_number 1','loop_','_atom_site_label','_atom_site_type_symbol',
      '_atom_site_fract_x','_atom_site_fract_y','_atom_site_fract_z','_atom_site_occupancy',
      'C1 C 0.04 0.5 0.5 1','O1 O 0.96 0.5 0.5 1','',
    ].join('\n');
    await writeFile(fixture,cif);
    await js(`(() => {
      const NativeWorker=window.Worker;
      window.cifEdges=[];
      window.Worker=class extends NativeWorker {
        constructor(...args) {
          super(...args);
          this.addEventListener("message",({data}) => {
            if (!data?.bondCifContacts || !data.bonds?.length || !data.bytes?.length) return;
            const bytes=new DataView(data.bytes.buffer,data.bytes.byteOffset,data.bytes.byteLength);
            const points=[];
            for (let i=2;i<data.bonds.length;i+=2) {
              const a=data.bonds[i]*29, b=data.bonds[i+1]*29;
              points.push([bytes.getFloat64(a+4,true),bytes.getFloat64(b+4,true)].sort((u,v)=>u-v));
            }
            window.cifEdges.push({r:data.cifRevision, points});
          });
        }
      };
    })()`);
    const el = id => 'document.getElementById('+JSON.stringify(id)+')';
    const show=el('bonds'), infer=el('bond-inference');
    await choose(fixture);
    await poll(state('importDrawn')+' === "2" && '+state('bondSource')+' === "cif-contacts"');
    assert.equal(await js('!'+show+'.disabled && !'+show+'.checked && '+infer+'.disabled'),true);
    await js(show+'.click()');
    await poll(state('bondCount')+' === "0"');
    await js(el('lattice-panel')+'.open=true;' + el('cif-na')+'.value="2";'+el('cif-repeat')+'.click()');
    await poll(state('importDeclared')+' === "4" && '+state('bondCount')+' === "1" && window.cifEdges.some(x=>x.points.length===1)');
    const [actual]=await js('window.cifEdges.findLast(x=>x.points.length===1).points');
    assert.ok(Math.abs(actual[0]-19.2)<1e-10 && Math.abs(actual[1]-20.8)<1e-10,JSON.stringify(actual));
    assert.equal((await metrics()).bondInstanceBytes,'8');
    assert.match(await js(el('bond-status')+'.textContent'), /不代表化学键级/);
    await js(el('cif-a')+'.value="40";'+el('cif-keep-cart')+'.checked=false;'+el('cif-apply')+'.click()');
    await poll(el('cif-status')+'.textContent.includes("晶胞视图已更新") && '+state('bondCount')+' === "0"');
    await js(el('cif-undo')+'.click()');
    await poll(state('bondCount')+' === "1"');
    assert.equal(await readFile(fixture,'utf8'),cif);
    const blocked=join(root,'file-supplied-contacts.cif');
    await writeFile(blocked,cif+'loop_\n_geom_bond_atom_site_label_1\n_geom_bond_atom_site_label_2\nC1 O1\n');
    await js('window.confirm=()=>true');
    await choose(blocked);
    await poll(state('importDrawn')+' === "2" && '+state('bondSource')+' === "cif-unsupported" && '+show+'.disabled');
    assert.equal((await metrics()).bondCount,undefined);
    await poll('!'+el('cif-prepare')+'.disabled');
    await js(el('cif-prepare')+'.click()');
    await poll(el('cif-status')+'.textContent.includes("无法保留这些键") && '+el('cif-save')+'.disabled');
    assert(!(await readdir(root)).some(x=>x.startsWith('atom-3d-derived-')));
    const supplied=await readFile(blocked,'utf8');
    assert.match(supplied, /_geom_bond_atom_site_label_1/);
    await choose(fixture);
    await poll(state('bondSource')+' === "cif-contacts" && !'+el('cif-prepare')+'.disabled');
    await js(el('cif-prepare')+'.click()');
    await poll('!'+el('cif-save')+'.disabled');
    await send('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:root});
    await js(el('cif-save')+'.click()');
    let saved;
    for(let i=0;i<120&&!saved;i++) {
      const name=(await readdir(root)).find(x=>/^atom-3d-derived-r.*\.cif$/.test(x));
      if(name)saved=join(root,name);else await sleep(50);
    }
    assert.ok(saved,'no-category derived CIF did not download');
    await choose(saved);
    await poll(state('bondSource')+' === "cif-contacts" && '+el('structure')+'.textContent.includes("atom-3d-derived-")');
    assert.equal(await readFile(blocked,'utf8'),supplied);
    assert.equal(await readFile(fixture,'utf8'),cif);
    console.log('CIF contacts: no wrapped chord in one cell; indexed edge 19.2→20.8 Å in two; cell edit/undo, file immutability and explicit-topology refusal passed.');
  }

  if (process.env.ATOM3D_SURFACE_PICK === '1') {
    const fixture = join(root, 'surface-pick.CHGCAR');
    await writeFile(fixture, ['Skew','1','4 0 0','1 5 0','0.5 0.25 3','Si','1','Direct',
      '.53 .49 .855','','4 3 4', ...[0,60,120,180].flatMap(v=>Array(3).fill(Array(4).fill(v).join(' ')))].join('\n')+'\n');
    const mode = 'document.querySelector("#density-pick-mode")';
    const result = 'document.querySelector("#density-pick-result").textContent';
    const rect = () => js(`(()=>{const r=${canvas}.getBoundingClientRect();return [r.left,r.top,r.width,r.height]})()`);
    const draw = () => js('new Promise(ok=>requestAnimationFrame(()=>requestAnimationFrame(()=>ok(true))))');
    const change = (id,v) => js(`(()=>{const e=document.getElementById('${id}');e.value='${v}';
      e.dispatchEvent(new Event(e.type==='range'?'input':'change'));})()`);
    const project = async (a,b,c) => {
      const [l,t,w,h]=await rect(), scale=1.8/Math.hypot(5.5,5.25,3);
      const [x,y,z]=[(4*a+b+.5*c-2.75)*scale,(5*b+.25*c-2.625)*scale,(3*c-1.5)*scale];
      const cy=Math.cos(-.42),sy=Math.sin(-.42),cp=Math.cos(.32),sp=Math.sin(.32);
      const vx=cy*x+sy*z, vy=cp*y-sp*(-sy*x+cy*z);
      const halfHeight=1.1/Math.min(w/h,1);
      return [Math.round(l+w/2+vx*h/(2*halfHeight)),Math.round(t+h/2-vy*h/(2*halfHeight))];
    };
    const clickAt = async ([x,y]) => {
      await send('Input.dispatchMouseEvent',{type:'mousePressed',x,y,button:'left',clickCount:1});
      await send('Input.dispatchMouseEvent',{type:'mouseReleased',x,y,button:'left',clickCount:1});
    };
    await js(`(()=>{
      const Original=window.Worker, replayed=new WeakSet(), hits=[], workers=[], requests=[];
      window.surfaceProbe={hits,workers,requests,replay(i,w) {
        const e = new MessageEvent('message',{data:hits[i]}); replayed.add(e);
        workers[w ?? workers.length-1].dispatchEvent(e);
      }, restore() {window.Worker=Original;}};
      window.Worker=class extends Original {
        constructor(path,options) {
          super(path,options);
          if (!String(path).endsWith('density-worker.js')) return;
          workers.push(this);
          this.addEventListener('message', e=>{
            if (!replayed.has(e) && ['surface-hit','surface-ray-error','surface-ray-stale','surface-ray-unavailable'].includes(e.data.kind)) {
              hits.push(e.data); e.stopImmediatePropagation();
            }
          });
        }
        postMessage(data,...args) {
          if (data.kind==='surface-ray') requests.push(data);
          return super.postMessage(data,...args);
        }
      };
    })()`);
    const loadSurface = async (path=fixture) => {
      await choose(path,'#density-file');
      await poll('!'+mode+'.disabled');
      await change('density-iso',1.5);
      await poll(state('densityState')+' === "ready" && Number('+state('densityIso')+')===1.5');
      await draw();
    };
    await loadSurface();
    assert.equal(await js(mode+'.checked'),false,'atoms remain default');
    const atom=await project(.53,.49,.855), visible=await project(.27,.42,.875);
    await clickAt(atom);
    await poll('document.querySelector("#selection").textContent.includes("Si")');
    assert.equal(await js('surfaceProbe.requests.length'),0,'default atom pick did not build an index');
    await js(mode+'.click()');
    const defer = async point => {
      const i=await js('surfaceProbe.hits.length');
      await clickAt(point);
      await poll('surfaceProbe.hits.length > '+i);
      return i;
    };
    const replay = i => js('surfaceProbe.replay('+i+')');
    const hit = await defer(visible);
    await replay(hit);
    const displayed=await js(result);
    assert.match(displayed,/等值 1\.500000.*分数坐标/);
    const coords=displayed.match(/\(([^)]+)\)/)[1].split(',').map(Number);
    assert.ok(coords.every((x,i)=>Math.abs(x-[.27,.42,.875][i])<.006),displayed);
    assert.ok(await js('surfaceProbe.hits[0].buildMs!==null'));
    const blocked = await defer(atom);
    assert.ok(await js(`(()=>{
      const p=surfaceProbe.requests[${blocked}], h=surfaceProbe.hits[${blocked}];
      // Mesh plane c=.875 is in front of the atom center c=.855. The
      // opaque sphere's front blocks it; the rear plane is also behind it.
      const s=1.8/Math.hypot(5.5,5.25,3), z=(3*.875-1.5)*s;
      const t=(z-p.ray[2])/p.ray[5];
      const atomCenterT=((3*.855-1.5)*s-p.ray[2])/p.ray[5];
      return p.ray[7]<t && t<atomCenterT && h.hit.length===0 && h.buildMs===null;
    })()`),'only front sphere depth can explain the top surface being blocked');
    await replay(blocked);
    assert.match(await js(result),/未点中/);
    const shiftToAtomRim = async ([x,y]) => {
      const [,,w,h]=await rect(), halfHeight=1.1/Math.min(w/h,1);
      // In view units 0.046 is outside the 50% radius (0.021) and
      // comfortably inside the 200% radius (0.084).
      return [Math.round(x+.046*h/(2*halfHeight)),y];
    };
    const rim=await shiftToAtomRim(atom);
    await change('atom-size',50);
    await draw();
    const behind=await defer(rim);
    await replay(behind);
    assert.match(await js(result),/等值 1\.500000.*分数坐标/,'small atom must not hide the surface at the rim');
    const held=await defer(rim);
    await change('atom-size',200);
    await replay(held);
    assert.equal(await js(result),'','resizing accepted a pick from the previous sphere size');
    await draw();
    const covered=await defer(rim);
    await replay(covered);
    assert.match(await js(result),/未点中/,'enlarged foreground atom must occlude the same ray');
    await js(mode+'.click()');
    await draw();
    {
      const before=await js('surfaceProbe.requests.length');
      const [left,top]=await rect();
      await clickAt([left+7,top+10]);
      await poll('document.querySelector("#selection").textContent.includes("未选中")');
      await clickAt(rim);
      await poll('document.querySelector("#selection").textContent.includes("Si")');
      assert.equal(await js('surfaceProbe.requests.length'),before,'normal atom picking sent a surface ray');
    }
    await change('atom-size',100);
    await js(mode+'.click()');
    await draw();
    const preStyle=await defer(rim);
    await change('atom-style','space-fill');
    await replay(preStyle);
    assert.equal(await js(result),'','style change accepted stale density hit');
    await draw();
    const fillBlocked=await defer(rim);
    await replay(fillBlocked);
    assert.match(await js(result),/未点中/,'space-fill sphere must cap the surface ray');
    await change('atom-style','ball-stick');
    await draw();
    const ballVisible=await defer(rim);
    await replay(ballVisible);
    assert.match(await js(result),/等值 1\.500000.*分数坐标/,'ordinary ball should reveal the same rim surface');
    const miss = await defer([(await rect())[0]+7,(await rect())[1]+10]);
    await replay(miss);
    assert.match(await js(result),/未点中/);

    // Older click, same mesh and camera: may not overwrite the latest click.
    const earlier=await defer(visible), later=await defer(atom);
    await replay(later);
    await replay(earlier);
    assert.match(await js(result),/未点中/);
    for (const [label, invalidate] of [
      ['hidden',async()=>{await js('document.querySelector("#density-visible").click()');}],
      ['zero alpha',async()=>{await change('density-opacity',0);}],
      ['camera',async()=>{await js(`${canvas}.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight'}))`);}],
      ['threshold',async()=>{await change('density-iso',1.75);}],
      ['atom mode',async()=>{await js(mode+'.click()');}],
    ]) {
      const stale=await defer(visible);
      await invalidate();
      await replay(stale);
      assert.equal(await js(result),'',label+' accepted an obsolete click');
      if (label==='hidden' || label==='zero alpha') {
        const before=await js('surfaceProbe.requests.length');
        await draw();
        await clickAt(visible);
        assert.equal(await js('surfaceProbe.requests.length'),before,label+' issued a surface ray');
      }
      if (label==='hidden') await js('document.querySelector("#density-visible").click()');
      if (label==='zero alpha') await change('density-opacity',58);
      if (label==='camera') await js('document.querySelector("#reset").click()');
      if (label==='threshold') {
        await poll(state('densityState')+' === "ready" && Number('+state('densityIso')+')===1.75');
        await change('density-iso',1.5);
        await poll(state('densityState')+' === "ready" && Number('+state('densityIso')+')===1.5');
      }
      if (label==='atom mode') await js(mode+'.click()');
      await draw();
    }
    const beforeDraw = await js(`(()=>{
      const c=${canvas}, r=c.getBoundingClientRect(), before=surfaceProbe.requests.length;
      c.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowLeft'}));
      for(const type of ['pointerdown','pointerup'])c.dispatchEvent(new PointerEvent(type,
        {pointerId:333,button:0,isPrimary:true,clientX:r.left+r.width/2,clientY:r.top+r.height/2}));
      return surfaceProbe.requests.length-before;
    })()`);
    assert.equal(beforeDraw,0,'picked camera not yet submitted');
    await js('document.querySelector("#reset").click()');
    await draw();
    const oldDocument = await defer(visible);
    await loadSurface();
    await js(mode+'.click()');
    const newDocument = await defer(visible);
    await replay(oldDocument); // intentionally inject old packet into new receiver
    assert.match(await js(result),/正在点选/);
    await replay(newDocument);
    assert.match(await js(result),/等值 1\.500000.*分数坐标/);
    const frontFixture=join(root,'surface-in-front.CHGCAR');
    await writeFile(frontFixture,(await readFile(fixture,'utf8')).replace('.53 .49 .855','.53 .49 .61'));
    await loadSurface(frontFixture);
    await change('atom-size',200);
    await js(mode+'.click()');
    await draw();
    const front=await defer(await shiftToAtomRim(await project(.53,.49,.61)));
    await replay(front);
    const frontResult=await js(result);
    assert.match(frontResult,/等值 1\.500000.*分数坐标/,'front surface must remain pickable over enlarged atom');
    assert.ok(Math.abs(Number(frontResult.match(/\(([^)]+)\)/)[1].split(',')[2])-.875)<.006,frontResult);
    await change('atom-size',100);
    await js('surfaceProbe.restore()');
    await choose(single);
    await poll(state('importState')+' === "complete" && !'+state('densityState'));
    console.log('Surface picking: analytic skew cell, nearest visible shell, variable-radius front/behind occlusion, default atom mode, and stale size/click/camera/alpha/mode/threshold/document rejection.');
  }

  if (process.env.ATOM3D_SURFACE_BUDGET === '1') {
    const result = await js(String.raw`(async()=>{
      const worker=new Worker('./density-worker.js',{type:'module'});
      const send=msg=>new Promise((ok,bad)=>{
        const timer=setTimeout(()=>bad(Error('budget probe timeout')),30000);
        worker.onmessage=e=>{clearTimeout(timer);ok(e.data);};
        worker.onerror=e=>{clearTimeout(timer);bad(Error(e.message));};
        worker.postMessage({document:7,instance:4,...msg});
      });
      try {
        const n=60, layers=72;
        const grid=Array.from({length:layers},(_,k)=>
          ((k===9?'120 ':k%2?'60 ':'0 ').repeat(n*n))+'\n').join('');
        const header=['pick budget','1','4 0 0','1 5 0','0.5 0.25 3','Si','1','Direct',
          '.53 .49 .855','',n+' '+n+' '+layers,''].join('\n');
        const file = new File([header,grid], 'budget.CHGCAR');
        await send({kind:'open',file});
        const frame = new Float64Array([0,0,0,1]), ray = new Float64Array([2,2,-1,0,0,1,0,8]);
        const mesh=await send({kind:'surface',seq:1,iso:.5,frame});
        if(mesh.kind!=='surface')throw Error(mesh.error);
        const attempts=[];
        for(let query=1;query<=2;query++)
          attempts.push((await send({kind:'surface-ray',seq:1,query,ray})).kind);
        const smaller=await send({kind:'surface',seq:2,iso:1.5,frame});
        if(smaller.kind!=='surface')throw Error(smaller.error);
        const next=await send({kind:'surface-ray',seq:2,query:3,ray});
        return {triangles:mesh.indices.length/3, attempts,
          reduced:smaller.indices.length/3, next:next.kind, rebuilt:next.buildMs!==null,
          hitLength:next.hit?.length};
      }finally{worker.terminate();}
    })()`);
    assert.ok(result.triangles>500000 && result.triangles<=1000000);
    assert.deepEqual(result.attempts,Array(2).fill('surface-ray-unavailable'));
    assert.ok(result.reduced>0 && result.reduced<500000);
    assert.equal(result.next,'surface-hit');
    assert.equal(result.rebuilt,true);
    assert.equal(result.hitLength,4);
    console.log(JSON.stringify({surfacePickBudget:result}));
  }

  if (process.env.ATOM3D_DENSITY_INDEX === '1') {
    const file = resolve(process.env.ATOM3D_DENSITY_FILE);
    await js(`(()=>{const x=document.createElement('input');x.id='index-fixture';x.type='file';
      x.hidden=true;document.body.append(x);})()`);
    await choose(file, '#index-fixture');
    const probe = async real => {
      const worker = new Worker('./density-worker.js', {type:'module'});
      const document = 103, instance = 9;
      const scope = {document,instance};
      const make = (kind,seq,other={}) => ({kind,seq,...scope,...other});
      const ask = packet => new Promise((ok,bad) => {
        const timer=setTimeout(()=>{worker.onmessage=null; bad(Error('density index response timeout'));},20000);
        worker.onerror=event=>{clearTimeout(timer);bad(Error(event.message));};
        worker.onmessage=({data})=>{clearTimeout(timer);ok(data);};
        worker.postMessage(packet);
      });
      const check = (test,label)=>{if(!test) throw Error(label);};
      try {
        const fixture = ['Skew','1.0','4 0 0','1 5 0','0.5 0.25 3','Si','1','Direct','0.375 0.2 0.3',...['','4 3 2'],...Array(6).fill('0 60 120 180')].join('\n')+'\n';
        const file = real ? window.document.querySelector('#index-fixture').files[0] : new File([fixture],'analytic CHGCAR');
        const ready=await ask(make('open',0,{file}));
        check(ready.kind==='ready' && ready.document===document && ready.instance===instance,'ready identity');
        const frame = new Float64Array([1.1,0.9,0.8,0.55]);
        const iso=real ? .2 : 1.5;
        const data = await ask(make('surface',1,{iso,frame}));
        check(data.kind==='surface' && data.indices.length>=3,'drawable mesh');
        const [cx,cy,cz,scale]=frame;
        const xyz=(a,b,c)=>{
          const q=ready.lattice;
          return [(q[0]*a+q[3]*b+q[6]*c-cx)*scale,(q[1]*a+q[4]*b+q[7]*c-cy)*scale,
                  (q[2]*a+q[5]*b+q[8]*c-cz)*scale];
        };
        const analyticRay=dir=>new Float64Array([...xyz(dir===1 ? -.3 : 1.3,.42,.52),dir,0,0,0,12]);
        const c = ready.lattice.slice(6,9), norm = Math.hypot(...c);
        const alongC = Array.from(c, x=>x/norm);
        const through = pt=>new Float64Array([...pt.map((x,i)=>x+6*alongC[i]), ...alongC.map(x=>-x),0,12]);
        const centerOf = ordinal=>[0,1,2].map(axis=>[0,1,2].reduce((v,k)=>
          v+data.positions[3*data.indices[3*ordinal+k]+axis]/3,0));
        const ray = real ? through(centerOf(29)) : analyticRay(1);
        const closest=(mesh,ray)=>{
          const [ox,oy,oz,dx,dy,dz,lo,hi]=ray;
          let best=hi, found=false;
          const p=mesh.positions, ix=mesh.indices;
          for(let i=0;i<ix.length;i+=3){
            const a=ix[i]*3,b=ix[i+1]*3,c=ix[i+2]*3;
            const ex=p[b]-p[a],ey=p[b+1]-p[a+1],ez=p[b+2]-p[a+2];
            const fx=p[c]-p[a],fy=p[c+1]-p[a+1],fz=p[c+2]-p[a+2];
            const hx=dy*fz-dz*fy,hy=dz*fx-dx*fz,hz=dx*fy-dy*fx;
            const det=ex*hx+ey*hy+ez*hz; if(Math.abs(det)<1e-12)continue;
            const sx=ox-p[a],sy=oy-p[a+1],sz=oz-p[a+2];
            const u=(sx*hx+sy*hy+sz*hz)/det; if(u<0||u>1)continue;
            const qx=sy*ez-sz*ey,qy=sz*ex-sx*ez,qz=sx*ey-sy*ex;
            const v=(dx*qx+dy*qy+dz*qz)/det;if(v<0||u+v>1)continue;
            const t=(fx*qx+fy*qy+fz*qz)/det;if(t>=lo&&t<=best){found=true;best=t;}
          }
          return found ? best : null;
        };
        const assertHit=(mesh,r,reply)=>{
          check(reply.kind==='surface-hit' && reply.document===document && reply.instance===instance,'active ray reply');
          const t=closest(mesh,r);
          if(t===null){check(reply.hit.length===0,'oracle miss');return false;}
          check(reply.hit.length===4 && Math.abs(t-reply.hit[0])<1e-7,'brute-force distance');
          const converted=xyz(...reply.hit.slice(1));
          check(converted.every((p,i)=>Math.abs(p-r[i]-r[i+3]*t)<1e-7),'fractional-to-view round trip');
          return true;
        };
        const stale=await ask(make('surface-ray',2,{ray,query:1}));
        check(stale.kind==='surface-ray-stale'&&stale.query===1,'wrong revision');
        // Even a matching numeric seq from another document must not produce a reply.
        worker.postMessage(make('surface-ray',1,{ray,document:document-1,query:123}));
        const cold=await ask(make('surface-ray',1,{ray,query:2}));
        check(cold.query===2 && cold.buildMs!==null && cold.indexBytes>0,'lazy cold index');
        const hadHit=assertHit(data,ray,cold);
        if(!real){
          check(hadHit && Math.abs(cold.hit[1]-.375)<1e-6,'analytic first plane');
          const reverse=analyticRay(-1);
          const back=await ask(make('surface-ray',1,{ray:reverse,query:3}));
          check(back.buildMs===null && assertHit(data,reverse,back) && Math.abs(back.hit[1]-.875)<1e-6,
            'analytic two-sided closest plane and index reuse');
        }
        const start=performance.now();
        let hits=0;
        for(let i=0;i<(real?32:8);i++){
          const r = real ? through(i===0 ? [500,500,500] : i%2 ? centerOf((i*1103)%(data.indices.length/3)) :
            xyz(.12+(i*7%31)/40,.15+(i*13%29)/42,.5)) : ray;
          const reply=await ask(make('surface-ray',1,{ray:r,query:10+i}));
          check(reply.buildMs===null&&reply.indexBytes===cold.indexBytes&&reply.query===10+i,'warm index reused');
          hits+=Number(assertHit(data,r,reply));
        }
        const warmWithOracleMs=performance.now()-start;
        if(real)check(hits>8 && hits<32,'real silicon probes include both hits and misses');
        const next=await ask(make('surface',2,{iso:real?.38:2.4,frame}));
        check(next.kind==='surface','new version');
        check((await ask(make('surface-ray',1,{ray,query:70}))).kind==='surface-ray-stale','previous index ruled out');
        const refreshed=await ask(make('surface-ray',2,{ray,query:71}));
        check(refreshed.buildMs!==null,'next revision rebuilds on demand');
        assertHit(next,ray,refreshed);
        const failed=await ask(make('surface',3,{iso,frame:new Float64Array([0,0,0,-1])}));
        check(failed.kind==='surface-error','reject invalid frame');
        check((await ask(make('surface-ray',3,{ray,query:80}))).kind==='surface-ray-stale','failed revision is not pickable');
        return {real,triangles:data.indices.length/3,indexBytes:cold.indexBytes,firstBuildMs:cold.buildMs,
          nextBuildMs:refreshed.buildMs,hitRays:hits,warmWithOracleMs};
      } finally {
        worker.terminate();
      }
    };
    const analyticIndex = await js('('+probe+')(false)');
    const realIndex = await js('('+probe+')(true)');
    console.log(JSON.stringify({surfaceIndex:{analytic:analyticIndex,real:realIndex}}));
  }

  if (process.env.ATOM3D_FPS === '1') {
    const hud = 'document.querySelector("#fps-hud")';
    const toggle = 'document.querySelector("#fps-switch")';
    assert.equal(await js(hud+'.hidden'), true);
    await js(toggle+'.click()');
    await poll(hud+'.textContent === "绘制 0.0 FPS"');
    const measured = await js(`new Promise(resolve=>{
      const canvas=document.querySelector('#scene'),hud=document.querySelector('#fps-hud');
      let n=0,peak=0;
      const step=()=>{
        canvas.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight',bubbles:true}));
        peak=Math.max(peak,Number(hud.textContent.match(/[0-9]+[.][0-9]+/)?.[0]??0));
        if(++n<190)requestAnimationFrame(step);else resolve(peak);
      };requestAnimationFrame(step);
    })`);
    assert(measured>1, 'viewer did not count active draws');
    await poll(hud+'.textContent === "绘制 0.0 FPS"');
    await js(toggle+'.click()');
    assert.equal(await js(hud+'.hidden'), true);
    console.log(JSON.stringify({fpsHud:{active:measured,idle:0,hiddenAfterToggle:true}}));
  }

  if (!(await js('document.querySelector("#structure").textContent.includes("exact-one")'))) {
    await choose(single);
    await poll(state('importState') + ' === "complete" && document.querySelector("#structure").textContent.includes("exact-one")');
  }
  const truncated = join(root, 'bad.xyz');
  await writeFile(truncated, '4\ntruncated\nH 0 0 0\n');
  await choose(truncated);
  await poll(state('importState') + ' === "error"');
  assert.match(await js('document.querySelector("#structure").textContent'), /exact-one/);

  if (process.env.ATOM3D_REPLACEMENT_ROLLBACK === '1') {
    const selected = 'document.querySelector("#selection").textContent';
    const enabled = '!document.querySelector("#edit-controls").disabled';
    const has = value => selected + '.includes(' + JSON.stringify(value) + ')';
    const click = id => js('document.getElementById(' + JSON.stringify(id) + ').click()');
    const pickCenter = async () => {
      await js('new Promise(ok=>requestAnimationFrame(()=>requestAnimationFrame(ok)))');
      const {x, y} = await js('(()=>{const r=' + canvas + '.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})()');
      await send('Input.dispatchMouseEvent', {type:'mousePressed', x, y, button:'left', clickCount:1});
      await send('Input.dispatchMouseEvent', {type:'mouseReleased', x, y, button:'left', clickCount:1});
    };
    const local = join(root, 'rollback-fixture.xyz');
    await writeFile(local, '1\nrollback fixture\nAu 2.5 -3.125 1.25\n');
    await choose(local);
    await poll(enabled + ' && document.querySelector("#structure").textContent.includes("rollback-fixture")');
    await pickCenter();
    await poll(has('Au · (2.5000'));
    await js('document.querySelector("#editor").open=true;document.querySelector("#edit-element").value="Si";document.querySelector("#edit-position").value="2.6 -3.125 1.25";document.querySelector("#edit-apply").click()');
    await poll(has('Si · (2.6000'));
    await send('Browser.setDownloadBehavior', {behavior:'allow',downloadPath:root});
    const exported = join(root, 'rollback-fixture-edited.xyz');
    const exportBytes = async () => {
      await rm(exported, {force:true});
      await click('edit-export');
      for (let i=0; i<100; i++) {
        try { return await readFile(exported, 'utf8'); }
        catch(e) { if(e.code!=='ENOENT') throw e; }
        await sleep(50);
      }
      throw Error('restored editable session did not export');
    };
    const before = await exportBytes();
    assert.match(before, /Si\s+2\.6/);
    const preserved = async () => {
      await poll(enabled + ' && ' + has('Si · (2.6000'));
      assert.equal(await js('document.querySelector("#edit-undo").disabled'),false);
      assert.equal(await exportBytes(),before);
    };
    for (let i=0; i<2; i++) {
      await choose(truncated);
      await poll(state('importState') + ' === "error"');
      await preserved();
    }
    const invalidTrajectory=join(root,'bad-trajectory.xyz');
    await writeFile(invalidTrajectory,'9\nbroken frame\nH 0 0 0\n');
    await choose(invalidTrajectory,'#trajectory-file');
    await poll(state('importState') + ' === "error"');
    await preserved();
    if (await js('!!document.querySelector("#density-file")')) {
      const invalidDensity=join(root,'bad-charge-density.vasp');
      await writeFile(invalidDensity,'Si\n1\n');
      await choose(invalidDensity,'#density-file');
      await poll(state('densityState') + ' === "error"');
      await preserved();
    }
    await click('edit-undo');
    await poll(has('Au · (2.5000'));
    await click('edit-redo');
    await poll(has('Si · (2.6000'));
    assert.equal(await exportBytes(),before);
    await choose(exported);
    await poll(enabled + ' && document.querySelector("#structure").textContent.includes("rollback-fixture-edited")');
    await pickCenter();
    await poll(has('Si · (2.6000'));
    assert.equal(await js('document.querySelector("#edit-undo").disabled'),true,'successful replacement inherited old undo history');
    console.log('Replacement rollback: repeated malformed XYZ, trajectory, optional CHGCAR, exact selection and undo/redo/export/reopen.');
    await choose(single);
    await poll(enabled + ' && document.querySelector("#structure").textContent.includes("exact-one.xyz")');
  }

  let full = null;
  let cadence = null;
  if (fullFile) {
    await choose(fullFile);
    await poll(state('importParsed') + ' > 1000 && ' + state('importState') + ' === "reading"', 60000);
    await choose(single);
    await poll(state('importDeclared') + ' === "1" && ' + state('importState') + ' === "complete"');
    await sleep(250);
    assert.equal((await metrics()).importParsed, '1', 'canceled import sent a stale result');

    beginRss();
    const fileSelectionAt = performance.now();
    await choose(fullFile);
    await poll(state('importState') + ' === "reading" && ' + state('importFirstPreviewMs'), 60000);
    await poll(state('importState') + ' === "complete" && ' + state('importParsed') + ' === ' + JSON.stringify(expectedRows), Number(process.env.ATOM3D_TIMEOUT_MS || 180000));
    full = await metrics();
    assert(+full.importFirstPreviewMs < +full.importCompleteMs);
    assert(+full.importDrawn <= 24576 && +full.importDrawn > 0);
    const rect = await js('(()=>{let r=' + canvas + '.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2,w:r.width,h:r.height}})()');
    const offsets = [0, 0.04, -0.04, 0.08, -0.08, 0.12, -0.12, 0.16, -0.16];
    let picked;
    for (const dx of offsets) {
      for (const dy of offsets) {
        const x = rect.x + dx * rect.w, y = rect.y + dy * rect.h;
        await send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: 1 });
        await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: 1 });
        picked = (await js('document.querySelector("#selection").textContent'))
          .match(/#(\d+) · ([A-Za-z]+) · \(([^)]+)\)/);
        if (picked) break;
      }
      if (picked) break;
    }
    const firstVerifiedCandidateMs = performance.now() - fileSelectionAt;
    assert(picked, 'no visible atom picked on the 10M fixture');
    let physical = 0, reference;
    const lines = createInterface({ input: createReadStream(fullFile), crlfDelay: Infinity });
    for await (const line of lines) {
      if (++physical === 2 + Number(picked[1])) { reference = line.trim().split(/\s+/); break; }
    }
    assert(reference, 'picked ID not found at the expected file row');
    assert.equal(picked[2], reference[0]);
    for (const [i, n] of picked[3].split(',').map(Number).entries())
      assert(Math.abs(n - Number(reference[i+1])) <= 0.000051, 'picked original coordinate differs');
    full = { ...await metrics(), verifiedSourceRow: Number(picked[1]), fileChooserToFirstSuccessfulScriptedPickMs:firstVerifiedCandidateMs };
    if (native) {
      await js('(()=>{const c=' + canvas + ';c.style.cssText="position:fixed;left:0;top:0;width:1920px;height:1080px";return true})()');
      await poll(canvas + '.width === 1920 && ' + canvas + '.height === 1080');
      cadence = await js('new Promise(resolve=>{const ds=[];let last=0;let n=0;const c=' + canvas +
        ';const step=t=>{if(last && n>=30)ds.push(t-last);last=t;c.dispatchEvent(new KeyboardEvent("keydown",{key:n%120<60?"ArrowRight":"ArrowLeft",bubbles:true}));if(++n<210){requestAnimationFrame(step)}else{const sorted=[...ds].sort((a,b)=>a-b);resolve({frames:ds.length,rawIntervalsMs:ds,p50:sorted[Math.floor(ds.length/2)],p95:sorted[Math.ceil(ds.length*.95)-1],max:sorted.at(-1),canvas:[c.width,c.height],dpr:devicePixelRatio,visibility:document.visibilityState,focused:document.hasFocus()})}};requestAnimationFrame(step)})');
    }

  }
  await finishRss('file');
  let bondScale = null;
  if (fullFile && process.env.ATOM3D_BOND_SCALE === '1') {
    beginRss();
    const before=await metrics();
    assert.equal(before.importState,'complete');
    await js('document.querySelector("#bond-mode").value="coordination";document.querySelector("#bond-mode").dispatchEvent(new Event("change",{bubbles:true}));document.querySelector("#bonds").click()');
    await poll(state('bondCount') + ' !== undefined && ' + state('bondInstanceBytes'));
    const first=await metrics();
    await js('new Promise(resolve=>{let n=0;const c='+canvas+';const step=()=>{c.dispatchEvent(new KeyboardEvent("keydown",{key:n%120<60?"ArrowRight":"ArrowLeft",bubbles:true}));if(++n<120)requestAnimationFrame(step);else resolve(true)};requestAnimationFrame(step)})');
    await sleep(100);
    const after=await metrics();
    const count=+after.bondCount, bytes=+after.bondInstanceBytes;
    assert.equal(bytes,count*8);
    assert(count<=49152 && +after.importDrawn<=24576);
    bondScale = {actualRows:Number(expectedRows),sample:+after.importDrawn,
        coldBonds:+first.bondCount,coldChecks:+first.bondCandidates,coldWorkerMs:+first.bondMs,
        lastBonds:count,lastChecks:+after.bondCandidates,lastWorkerMs:+after.bondMs,
        instanceBytes:bytes,viewPackets:+after.snapshotPayloads,reused:+after.snapshotReused,
        truncated:after.bondTruncated==='1'};
    console.log(JSON.stringify({bondScale}));
    await finishRss('bond');
    await js('document.querySelector("#bonds").click()');
  }
  await js('document.querySelector("#demo").click()');
  await poll('document.querySelector("#structure").textContent.includes("LiFePO")');
  assert.equal(unexpected.length, 0, unexpected.join('\n'));
  assert(services.every(x => x.startsWith(origin + '/')), 'unexpected off-origin request');
  if (baselineOutput) {
    for (const m of [cadence,periodic?.cadence].filter(Boolean)){
      assert.deepEqual(m.canvas,[1920,1080]);
      assert.equal(m.dpr,1);
      assert.equal(m.visibility,'visible');
      assert.equal(m.rawIntervalsMs.length,180);
    }
    await writeFile(resolve(baselineOutput),JSON.stringify({
      schema:1,source:process.env.ATOM3D_SOURCE_SHA,artifact:process.env.ATOM3D_ARTIFACT_SHA,
      fixture:process.env.ATOM3D_FIXTURE_SHA,environment:macEnvironment(),chrome:await send('Browser.getVersion'),
      timestamp:new Date().toISOString(),surfaceMode,adapter,full,cadence,periodic,bondScale,trajectoryBenchmark,densityTimings,densityVisual,processRss,
      methodology:'rAF not presentation; process-tree RSS sums shared pages and is sampled, not exact high water; fresh browser profile, filesystem cache uncontrolled',
    },null,2)+'\n',{flag:'wx'});
  }
  console.log(JSON.stringify({
    smoke: 'LiFePO4 + file picker + exact source pick + malformed rollback' + (full ? ' + cancel + ' + expectedRows + ' rows' : ''),
    full, cadence, periodic, adapter,
    caveat: native ? 'rAF pacing, not physical presentation or GPU time' : 'Headless SwiftShader; no M5 performance claim',
  }, null, 2));
} finally {
  if (stopRss) await stopRss();
  socket?.close();
  if (chrome?.exitCode == null) chrome?.kill('SIGKILL');
  if (server && server.exitCode == null) server.kill();
  await rm(root, { recursive: true, force: true }).catch(() => {});
}
