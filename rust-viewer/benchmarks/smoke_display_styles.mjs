// Same browser entry point as the main suite; these hooks run only in QA.
import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

export const displayStyleProbe = `(() => {
  const p=window.styleProbe={atoms:0,edges:0,views:0,bondViews:0,draws:0,submits:0,cam:null};
  const labels=new WeakMap();
  const queues=GPUQueue.prototype, passes=GPURenderPassEncoder.prototype;
  const write=queues.writeBuffer, submit=queues.submit, set=passes.setPipeline, draw=passes.draw;
  const WorkerClass=window.Worker;
  queues.writeBuffer=function(buffer,off,data,...rest) {
    if(buffer.label==='shared atom vertex and bond position buffer') p.atoms++;
    if(buffer.label==='compact indexed bond edges') p.edges++;
    if(buffer.label==='camera' && off===0) {
      const v=ArrayBuffer.isView(data)?new DataView(data.buffer,data.byteOffset,data.byteLength):new DataView(data);
      const f=Array.from({length:36},(_,i)=>v.getFloat32(4*i,true));
      p.cam={v:f.slice(0,16),q:f.slice(16,32),perAngstrom:f[35],mono:v.getUint32(148,true)};
    }
    return write.call(this,buffer,off,data,...rest);
  };
  queues.submit=function(...args){p.submits++;return submit.apply(this,args);};
  passes.setPipeline=function(pipe){labels.set(this,pipe.label);return set.call(this,pipe);};
  passes.draw=function(...args){if(labels.get(this)==='indexed bond impostors')p.draws++;return draw.apply(this,args);};
  window.Worker=class extends WorkerClass {
    postMessage(message,...args) {
      if(message?.kind==='view') {p.views++;if(message.bonds)p.bondViews++;}
      return super.postMessage(message,...args);
    }
  };
})()`;

export async function verifyDisplayStyles({js,poll,send,choose,metrics,state,canvas,root,dist}) {
  const el=id=>'document.getElementById('+JSON.stringify(id)+')';
  const chooseSelect=(id,name)=>js(el(id)+'.value='+JSON.stringify(name)+';'+el(id)+'.dispatchEvent(new Event("change",{bubbles:true}))');
  const pointFile=join(root,'carbon-oxygen-style.xyz');
  const source='2\nFixed frame\nC -3 0 0\nO 3 0 0\n';
  await writeFile(pointFile,source);
  await choose(pointFile);
  await poll(state('importDrawn')+' === "2" && styleProbe.cam?.perAngstrom===0');
  const stats=()=>js('(()=>{const {cam,...s}=styleProbe;return s;})()');
  const stable=(a,b)=>{for(const k of ['atoms','edges','views','bondViews']) assert.equal(b[k],a[k],k+' changed for a presentation-only switch');};
  const initial=await stats();
  await chooseSelect('atom-style','space-fill');
  await poll('Math.abs(styleProbe.cam.perAngstrom-.3)<1e-6');
  stable(initial,await stats());
  const points=await js(`(() => {
    const {v,q,perAngstrom}=styleProbe.cam;
    const r=${canvas}.getBoundingClientRect();
    return [-.9,.9].map(x=>({
      x:r.left+(1+(v[0]*x+v[12])*q[0])*r.width/2,
      y:r.top+(1-((v[1]*x+v[13])+1.60*perAngstrom)*q[5])*r.height/2,
    }));
  })()`);
  const pixel=async p=>{
    const snap=await send('Page.captureScreenshot',{format:'png',captureBeyondViewport:false,
      clip:{x:Math.floor(p.x),y:Math.floor(p.y),width:1,height:1,scale:1}});
    return js(`(async()=>{const raw=atob('${snap.data}');const arr=Uint8Array.from(raw,c=>c.charCodeAt(0));const im=await createImageBitmap(new Blob([arr],{type:'image/png'}));const c=new OffscreenCanvas(1,1).getContext('2d');c.drawImage(im,0,0);return Array.from(c.getImageData(0,0,1,1).data);})()`);
  };
  if(process.env.ATOM3D_STYLE_PIXELS==='1') {
    const [c,o]=[await pixel(points[0]),await pixel(points[1])];
    await chooseSelect('atom-style','ball-stick');
    await poll('styleProbe.cam.perAngstrom===0');
    const [bgc,bgo]=[await pixel(points[0]),await pixel(points[1])];
    assert(c.slice(0,3).reduce((sum,n,i)=>sum+Math.abs(n-bgc[i]),0)>30,JSON.stringify({c,bgc}));
    assert.deepEqual(o,bgo,'oxygen silhouette went outside its radius');
    await chooseSelect('atom-style','space-fill');
    await poll('Math.abs(styleProbe.cam.perAngstrom-.3)<1e-6');
  }
  const pick=async p=>{
    await send('Input.dispatchMouseEvent',{type:'mousePressed',...p,button:'left',clickCount:1});
    await send('Input.dispatchMouseEvent',{type:'mouseReleased',...p,button:'left',clickCount:1});
  };
  await pick(points[0]);
  await poll(el('selection')+'.textContent.includes("C · (-3.0000")');
  await pick(points[1]);
  await poll(el('selection')+'.textContent.includes("未选中")');
  await chooseSelect('atom-palette','mono');
  await poll('styleProbe.cam.mono===1');
  stable(initial,await stats());
  assert.equal(await readFile(pointFile,'utf8'),source);
  await chooseSelect('atom-style','ball-stick');
  await choose(join(dist,'samples','ethene.sdf'));
  await poll(state('bondDouble')+' === "1" && styleProbe.draws > 0 && styleProbe.cam.perAngstrom===0');
  const withBonds=await stats();
  await chooseSelect('atom-style','space-fill');
  await poll('styleProbe.cam.perAngstrom>0 && styleProbe.submits>'+withBonds.submits);
  const without=await stats();
  assert.equal(without.draws,withBonds.draws);
  assert.equal(await js(el('bonds')+'.checked'),true);
  await chooseSelect('atom-style','ball-stick');
  await poll('styleProbe.draws>'+without.draws);
  stable(withBonds,await stats());
  assert.equal((await metrics()).bondDouble,'1');
  await chooseSelect('atom-palette','element');
  console.log('Display styles: C hit/O miss at 1.60 Å; no model/edge upload or Worker view on style/palette changes; file double bond restored; pixels='+ (process.env.ATOM3D_STYLE_PIXELS==='1'));
}
