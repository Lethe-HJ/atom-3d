// Loaded on first explicit preparation. The Rust renderer owns the snapshot
// and GPU validation; this panel only coordinates the job and file download.
const by = id => document.getElementById(id);
const canvas = by('scene'), status = by('png-status'), start = by('png-prepare');
const cancel = by('png-cancel'), save = by('png-save');
const request = '__atom3dPngProbeRequest', result = '__atom3dPngProbeResult';
let serial = 0, active = null, ready = null, encoder, timer;
const wake = () => canvas.dispatchEvent(new Event('atom3d-image-capture'));
const note = text => { status.textContent = text; };
function buttons() {
  start.disabled = !!active;
  cancel.disabled = !active;
  save.disabled = !ready || !!active;
}
function stop(text) {
  clearTimeout(timer);
  active = null;
  window[request] = undefined;
  if (encoder) { encoder.terminate(); encoder = undefined; }
  note(text);
  buttons();
}
export function prepare() {
  if (active) return;
  ready = null;
  const id = ++serial;
  active = { id, scale: Number(by('png-scale').value), transparent: by('png-transparent').checked };
  window[request] = active;
  note('正在捕获下一帧视图…');
  buttons();
  timer = setTimeout(() => stop('导出未完成。请重试或缩小尺寸。'), 25_000);
  wake();
}
start.addEventListener('click', prepare);
cancel.addEventListener('click', () => stop('已取消导出。'));
save.addEventListener('click', () => {
  if (!ready || active) return;
  const link = document.createElement('a');
  const url = URL.createObjectURL(ready.blob);
  link.href = url;
  link.download = 'atom-3d-' + ready.width + 'x' + ready.height + '.png';
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  note('已发起 PNG 下载。');
});
window.addEventListener('atom3d-image-result', () => {
  const data = window[result];
  window[result] = undefined;
  if (!active) return;
  if (data?.id !== active.id) { if (window[request]?.id === active.id) wake(); return; }
  if (data.error) { stop(/[㐀-鿿]/.test(data.error) ? data.error : '无法捕获图像，请缩小尺寸后重试。'); return; }
  note('正在编码 PNG…');
  try {
    const id = data.id;
    encoder = new Worker(new URL('./image-export-worker.js', import.meta.url), {type:'module'});
    encoder.onmessage = ({data: payload}) => {
      if (active?.id !== id || payload.id !== id) return;
      if (payload.kind !== 'png-ready' || !(payload.png instanceof Uint8Array) || payload.png.length < 24) { stop('PNG 编码失败。请重试。'); return; }
      ready = {blob: new Blob([payload.png], {type:'image/png'}),width:data.width,height:data.height};
      stop(ready.width + ' × ' + ready.height + ' PNG 已准备，可下载。');
    };
    encoder.onerror = () => { if (active?.id === id) stop('无法加载编码器。请重试。'); };
    encoder.postMessage(data, [data.pixels.buffer]);
  } catch { stop('无法启动 PNG 编码。请重试。'); }
});
