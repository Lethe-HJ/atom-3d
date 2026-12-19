// This function runs inside Chrome, not Node. It uses the GPU buffers
// captured from the tested renderer, not another upload or generated positions.
export async function scanCoordinates(packed, expected) {
  const bindings = window.fullDrawQABuffers;
  const d = bindings[0].device;
  const wgsl = await (await fetch('./full_grid_raster.wgsl')).text();
  const module = d.createShaderModule({code: wgsl + `
    @group(0) @binding(5) var<storage,read_write> sums: array<u32>;
    var<workgroup> scratch: array<u32,128>;
    fn raw_xyz(id: u32) -> vec3<f32> {
      let first = atoms[id*3u/2u];
      let second = atoms[id*3u/2u+1u];
      let odd = id % 2u != 0u;
      return vec3(sign_extend_i16(select(first,first>>16u,odd)),
                  sign_extend_i16(select(first>>16u,second,odd)),
                  sign_extend_i16(select(second,second>>16u,odd)));
    }
    @compute @workgroup_size(128)
    fn read_coordinates(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
      let id = group.x * 128u + lane;
      var h = 0u;
      ${packed ? 'if xyz_packed_valid(group.x, lane) { let p=vec3<i32>(xyz_unpack(group.x,lane));'
                 : 'if id < arrayLength(&atoms)*2u/3u { let p=vec3<i32>(raw_xyz(id));'}
        h = (bitcast<u32>(p.x) * 31u) ^ (bitcast<u32>(p.y) * 131u) ^ (bitcast<u32>(p.z) * 257u);
      }
      scratch[lane] = h;
      workgroupBarrier();
      for(var step=64u; step!=0u; step>>=1u) {
        if lane < step { scratch[lane] += scratch[lane+step]; }
        workgroupBarrier();
      }
      if lane==0u { sums[group.x]=scratch[0]; }
    }
  `});
  const pipeline = await d.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'read_coordinates'}});
  let total=0;
  const dispatches=bindings.map(({base,count,atoms,device})=>{
    if(device!==d || base!==total || count<=0) throw Error('Invalid scan binding sequence');
    total+=count;
    const groups=Math.ceil(count/128);
    const out=d.createBuffer({size:groups*4,usage:GPUBufferUsage.STORAGE|GPUBufferUsage.COPY_SRC});
    const bind=d.createBindGroup({layout:pipeline.getBindGroupLayout(0),entries:[
      {binding:2,resource:{buffer:atoms}}, {binding:5,resource:{buffer:out}},
    ]});
    return {groups,out,bind,count};
  });
  if(total!==expected) throw Error('Incomplete scan coverage');
  const run=async()=>{
    const start=performance.now();
    const enc=d.createCommandEncoder();const pass=enc.beginComputePass();
    pass.setPipeline(pipeline);
    for(const {groups,bind} of dispatches){pass.setBindGroup(0,bind);pass.dispatchWorkgroups(groups);}
    pass.end();d.queue.submit([enc.finish()]);
    await d.queue.onSubmittedWorkDone();
    return performance.now()-start;
  };
  await d.queue.onSubmittedWorkDone();
  try {
    await run();await run();
    const ms=[];
    for(let i=0;i<5;i++) ms.push(await run());
    const last=dispatches.length-1;
    const probes=[[0,0],[last,dispatches[last].groups-1]];
    const read=d.createBuffer({size:8,usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.MAP_READ});
    let checks=[];
    try{
      const enc=d.createCommandEncoder();
      for(let i=0;i<probes.length;i++){
        const [chunk,g]=probes[i];
        enc.copyBufferToBuffer(dispatches[chunk].out,g*4,read,i*4,4);
      }
      d.queue.submit([enc.finish()]);await read.mapAsync(GPUMapMode.READ);
      const checked=new Uint32Array(read.getMappedRange());
      checks=probes.map(([chunk,g],i)=>{
        const source=window.atom3dJsCoordinates[chunk];
        let sum=0;
        for(let j=g*128;j<Math.min(g*128+128,source.length/3);j++){
          const h=Math.imul(source[j*3],31)^Math.imul(source[j*3+1],131)^Math.imul(source[j*3+2],257);
          sum=(sum+h)>>>0;
        }
        if(checked[i]!==sum) throw Error('Scan checksum mismatch');
        return checked[i];
      });
    }finally{read.destroy();}
    return {ms,checks,median:ms.toSorted((a,b)=>a-b)[2]};
  }finally{for(const {out} of dispatches) out.destroy();}
}
