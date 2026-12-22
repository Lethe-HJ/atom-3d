// Loaded on first opening the export panel. The Rust renderer owns the snapshot
// and GPU validation; this panel only coordinates the job and file download.
const by = id => document.getElementById(id);
const canvas = by('scene'), status = by('png-status'), start = by('png-prepare');
const cancel = by('png-cancel'), save = by('png-save');
const menu=by('png-menu'), select=by('png-scale'), limit=by('png-limit'), coverage=by('png-coverage');
const optionsKey='__atom3dPngOptions', wanted='__atom3dPngOptionsWanted';
let options=null, choices=new Map();
const dimensions=(w,h)=>w+' × '+h;
function updateOptions() {
  const next=window[optionsKey];
  if (!next || !menu.matches(':popover-open')) return;
  options=next;
  const {baseWidth:w,baseHeight:h,samples,one,two,bestWidth:x,bestHeight:y}=next;
  const prior=select.value;
  choices=new Map();
  if(one) choices.set('1',{width:w,height:h,label:'当前尺寸 · '+dimensions(w,h)});
  if(two) choices.set('2',{width:2*w,height:2*h,label:'双倍分辨率 · '+dimensions(2*w,2*h)});
  if(x && y && !(one && x===w && y===h) && !(two && x===2*w && y===2*h)){
    choices.set('fit',{width:x,height:y,label:(x<w?'缩小至':'最大可用')+' · '+dimensions(x,y)});
  }
  select.replaceChildren(...Array.from(choices, ([key,v])=>new Option(v.label,key)));
  if(!choices.size) select.add(new Option('暂无可用尺寸',''));
  if(choices.has(prior)) select.value=prior;
  limit.textContent='当前画布 '+dimensions(w,h)+(samples===4?' · 4× 抗锯齿':' · 无多重采样')+
    (two?'。':!one && choices.size?'。当前尺寸已超出预算或设备限制，请选用较小尺寸。':choices.size?'。双倍分辨率超出当前预算或设备限制。':'。请缩小视图后重试。');
  buttons();
}
let dprTimer;
function watchDpr() {
  clearInterval(dprTimer);
  let previous=devicePixelRatio;
  // A DPR-only move need not produce a ResizeObserver callback on the canvas.
  // Poll only while the popover is open and redraw only on a change.
  dprTimer=setInterval(()=>{
    if(devicePixelRatio!==previous){previous=devicePixelRatio; wake();}
  },250);
}
export function open() {
  if(!menu.matches(':popover-open')) return;
  options=null; choices.clear(); select.replaceChildren(new Option('正在计算…',''));
  limit.textContent='正在检查当前画布和设备限制。';
  window[optionsKey]=undefined;
  window[wanted]=true;
  watchDpr();
  buttons();
  wake();
}
menu.addEventListener('toggle',event=>{
  if(event.newState==='open') open();
  else { window[wanted]=false; clearInterval(dprTimer); }
});
window.addEventListener('atom3d-image-options',updateOptions);
const request = '__atom3dPngProbeRequest', result = '__atom3dPngProbeResult';
let serial = 0, active = null, ready = null, encoder, timer;
const wake = () => canvas.dispatchEvent(new Event('atom3d-image-capture'));
const note = text => { status.textContent = text; };
function buttons() {
  start.disabled = !!active || !choices.has(select.value);
  select.disabled = !!active || !choices.size;
  cancel.disabled = !active;
  save.disabled = !ready || !!active;
}
function showCoverage(message='') { coverage.textContent=message; coverage.hidden=!message; }
function stop(text) {
  clearTimeout(timer);
  active = null;
  window[request] = undefined;
  if (encoder) { encoder.terminate(); encoder = undefined; }
  if(!ready) showCoverage();
  note(text);
  buttons();
}
export function prepare() {
  if (active || !options || !choices.has(select.value)) return;
  ready = null;
  showCoverage();
  const id = ++serial;
  const choice=choices.get(select.value);
  active = {id,width:choice.width,height:choice.height,baseWidth:options.baseWidth,baseHeight:options.baseHeight,
    samples:options.samples,transparent:by('png-transparent').checked};
  window[request] = active;
  note('正在捕获下一帧视图…');
  buttons();
  timer = setTimeout(() => stop('导出未完成。请重试或缩小尺寸。'), 25_000);
  wake();
}
start.addEventListener('click', prepare);
select.addEventListener('change', buttons);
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
  const {drawn,total,loaded,partial,virtualAtoms}=data;
  const n=x=>Number(x).toLocaleString('zh-CN');
  let captured='';
  if(partial) captured=total===undefined?'结构正在载入；本次捕获当前视图。':
    '载入中：已读 '+n(loaded)+' / '+n(total)+'；本次绘制 '+n(drawn)+' 个原子。';
  else if(total!==undefined && drawn<total) captured='本次绘制 '+n(drawn)+' / '+n(total)+(virtualAtoms?' 个虚拟原子':' 个原子')+'；提高分辨率不会补绘。';
  showCoverage(captured);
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
