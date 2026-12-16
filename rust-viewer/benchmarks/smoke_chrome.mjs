// Isolated Chrome/WebGPU smoke with real file picker input via DevTools.
// Usage: node benchmarks/smoke_chrome.mjs /path/to/chrome-headless-shell [10M.xyz]
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createReadStream } from 'node:fs';
import { createInterface } from 'node:readline';
import { mkdtemp, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';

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
const native = process.env.ATOM3D_NATIVE_CHROME === '1';
const headed = native && process.env.ATOM3D_HEADED === '1';
const server = remoteUrl ? null : spawn('python3', ['-u', '-c', serverCode],
  { cwd: fileURLToPath(new URL('../dist/', import.meta.url)), stdio: ['ignore', 'pipe', 'ignore'] });
let chrome, socket;
const services = [];
try {
  const [port] = server ? await Promise.race([once(server.stdout, 'data'), once(server, 'exit').then(() => {
    throw new Error('HTTP server did not start'); })]) : [];
  const url = remoteUrl || ('http://127.0.0.1:' + String(port).trim() + '/');
  const origin = new URL(url).origin;
  const flags = [
    ...(!headed ? [native ? '--headless=new' : '--headless'] : []),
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
    if (response.exceptionDetails) throw new Error(expression + ': ' + response.result.description);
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
  const choose = async path => {
    const { root: doc } = await send('DOM.getDocument');
    const { nodeId } = await send('DOM.querySelector', { nodeId: doc.nodeId, selector: '#file' });
    await send('DOM.setFileInputFiles', { nodeId, files: [path] });
  };
  const canvas = 'document.querySelector("#scene")';
  const state = key => canvas + '.dataset.' + key;
  const metrics = () => js('({...'+ canvas + '.dataset})');

  await send('Runtime.enable');
  await send('Network.enable');
  await send('Page.navigate', { url });
  await poll('document.querySelector("#file") && !document.querySelector("#file").disabled');
  assert.match(await js('document.querySelector("#structure").textContent'), /28/);
  const adapter = await js("(async()=>{const a=await navigator.gpu.requestAdapter();return a&&{vendor:a.info.vendor,architecture:a.info.architecture,description:a.info.description,device:a.info.device,fallback:a.info.isFallbackAdapter}})()");
  assert(adapter, 'No WebGPU adapter available');
  if (native) assert.equal(adapter.fallback, false, 'selected a fallback adapter');
  console.log(JSON.stringify({ adapter, mode: headed ? 'foreground candidate' : 'headless' }));

  const single = join(root, 'exact-one.xyz');
  await writeFile(single, '1\r\nsmoke\r\nAu 2.5 -3.125 1.25');
  await choose(single);
  await poll(state('importState') + ' === "complete" && ' + state('importFirstPreviewMs'));
  assert.equal((await metrics()).importDrawn, '1');
  const { x, y } = await js('(()=>{let r=' + canvas + '.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})()');
  await send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: 1 });
  await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: 1 });
  await poll('document.querySelector("#selection").textContent.includes("2.5000, -3.1250, 1.2500")');
  assert.match(await js('document.querySelector("#selection").textContent'), /#1.*Au/);
  assert((await metrics()).importFirstPickMs);

  const truncated = join(root, 'bad.xyz');
  await writeFile(truncated, '4\ntruncated\nH 0 0 0\n');
  await choose(truncated);
  await poll(state('importState') + ' === "error"');
  assert.match(await js('document.querySelector("#structure").textContent'), /exact-one/);

  let full = null;
  let cadence = null;
  if (fullFile) {
    await choose(fullFile);
    await poll(state('importParsed') + ' > 1000 && ' + state('importState') + ' === "reading"', 60000);
    await choose(single);
    await poll(state('importDeclared') + ' === "1" && ' + state('importState') + ' === "complete"');
    await sleep(250);
    assert.equal((await metrics()).importParsed, '1', 'canceled import sent a stale result');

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
    full = { ...await metrics(), verifiedSourceRow: Number(picked[1]) };
    if (native) {
      await js('(()=>{const c=' + canvas + ';c.style.cssText="position:fixed;left:0;top:0;width:1920px;height:1080px";return true})()');
      await poll(canvas + '.width === 1920 && ' + canvas + '.height === 1080');
      cadence = await js('new Promise(resolve=>{const ds=[];let last=0;let n=0;const c=' + canvas +
        ';const step=t=>{if(last && n>=30)ds.push(t-last);last=t;c.dispatchEvent(new KeyboardEvent("keydown",{key:n%120<60?"ArrowRight":"ArrowLeft",bubbles:true}));if(++n<210){requestAnimationFrame(step)}else{ds.sort((a,b)=>a-b);resolve({frames:ds.length,p50:ds[Math.floor(ds.length/2)],p95:ds[Math.ceil(ds.length*.95)-1],max:ds.at(-1),canvas:[c.width,c.height],dpr:devicePixelRatio,visibility:document.visibilityState})}};requestAnimationFrame(step)})');
    }

  }
  await js('document.querySelector("#demo").click()');
  await poll('document.querySelector("#structure").textContent.includes("LiFePO")');
  assert.equal(unexpected.length, 0, unexpected.join('\n'));
  assert(services.every(x => x.startsWith(origin + '/')), 'unexpected off-origin request');
  console.log(JSON.stringify({
    smoke: 'LiFePO4 + file picker + exact source pick + malformed rollback' + (full ? ' + cancel + ' + expectedRows + ' rows' : ''),
    full, cadence, adapter,
    caveat: native ? 'rAF pacing, not physical presentation or GPU time' : 'Headless SwiftShader; no M5 performance claim',
  }, null, 2));
} finally {
  socket?.close();
  if (chrome?.exitCode == null) chrome?.kill('SIGKILL');
  if (server && server.exitCode == null) server.kill();
  await rm(root, { recursive: true, force: true }).catch(() => {});
}
