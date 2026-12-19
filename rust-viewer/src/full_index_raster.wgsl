// Benchmark grid encoded as (columns, rows, count, scale). Every valid GPU
// lane expands one unique atom and computes its sphere samples every frame.
struct Camera {
    view: mat4x4<f32>,
    projection: mat4x4<f32>,
    view_projection: mat4x4<f32>,
    params: vec4<f32>,
    selection: vec4<u32>,
};
struct Settings { width: u32, height: u32, columns: u32, rows: u32 };
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> size: Settings;
@group(0) @binding(3) var<storage,read_write> image: array<atomic<u32>>;
var<workgroup> tile_keys: array<atomic<u32>,64>;

fn projected(col: u32, row: u32, width: u32) -> vec3<f32> {
    let xy = vec2(f32(2*col)-f32(width-1),f32(2*row)-f32(size.rows-1)) * camera.params.z;
    let q = (camera.view_projection * vec4(xy,0.0,1.0)).xyz;
    return vec3((q.xy * vec2(0.5,-0.5)+0.5)*vec2(f32(size.width),f32(size.height)),q.z);
}
fn depth_key(z: f32) -> u32 {
    return (u32(clamp(1.0-z,0.0,1.0) * 1048574.0) + 1u) << 12u;
}
fn address_ok(pixel: vec2<i32>) -> bool {
    return all(pixel >= vec2(0)) && pixel.x < i32(size.width) && pixel.y < i32(size.height);
}
fn sample_sphere(pixel: vec2<i32>, uv: vec2<f32>, qz: f32, dz: f32, tile_base: vec2<i32>, mode: u32) {
    let d2 = dot(uv,uv);
    if d2 > 1.0 || !address_ok(pixel) { return; }
    let idx = u32(pixel.y)*size.width + u32(pixel.x);
    var seen = 0u;
    if mode == 2u {
        seen = atomicLoad(&image[idx]);
        if (seen >> 12u) > (depth_key(qz+min(0.0,dz)) >> 12u) { return; }
    }
    let nz = sqrt(max(0.0,1.0-d2));
    let light = 0.37 + 0.63 * max(0.0,dot(vec3(uv,nz),normalize(vec3(-0.6,0.9,1.6))));
    let key = depth_key(qz+dz*nz) | (2u << 8u) | u32(light*255.0 + 0.5);
    if mode == 1u {
        let local = pixel - tile_base;
        if all(local >= vec2(0)) && all(local < vec2(8)) {
            atomicMax(&tile_keys[u32(local.y)*8u+u32(local.x)],key);
        } else {
            atomicMax(&image[idx],key);
        }
    } else if key > seen {
        atomicMax(&image[idx],key);
    }
}
fn radius() -> vec2<f32> {
    return abs(vec2(camera.projection[0].x,camera.projection[1].y)*camera.params.x)
        * (vec2(f32(size.width),f32(size.height))*0.5);
}
fn splat(p: vec3<f32>, r: vec2<f32>, tile_base: vec2<i32>, mode: u32) {
    let dz = camera.projection[2].z * camera.params.x;
    let inv = 1.0/r;
    if all(r < vec2(1.0)) {
        let base = vec2<i32>(floor(p.xy-0.5));
        let uv = (vec2<f32>(base)+0.5-p.xy)*(inv*vec2(1.0,-1.0));
        sample_sphere(base,uv,p.z,dz,tile_base,mode);
        sample_sphere(base+vec2(1,0),uv+vec2(inv.x,0.0),p.z,dz,tile_base,mode);
        sample_sphere(base+vec2(0,1),uv-vec2(0.0,inv.y),p.z,dz,tile_base,mode);
        sample_sphere(base+vec2(1),uv+vec2(inv.x,-inv.y),p.z,dz,tile_base,mode);
    } else {
        let lo = max(vec2<i32>(floor(p.xy-r)),vec2(0));
        let hi = min(vec2<i32>(floor(p.xy+r)),vec2(i32(size.width),i32(size.height))-1);
        for(var y=lo.y; y<=hi.y; y++) {
            for(var x=lo.x; x<=hi.x; x++) {
                let pixel=vec2(x,y);
                let uv=(vec2<f32>(pixel)+0.5-p.xy)*(inv*vec2(1.0,-1.0));
                sample_sphere(pixel,uv,p.z,dz,tile_base,mode);
            }
        }
    }
}
fn row_width(row: u32) -> u32 {
    return min(size.columns,camera.selection.y-row*size.columns);
}
@compute @workgroup_size(128)
fn index_direct(@builtin(global_invocation_id) id: vec3<u32>) {
    let width = row_width(id.y);
    if id.x < width {
        splat(projected(id.x,id.y,width),radius(),vec2(0),0u);
    }
}
@compute @workgroup_size(128)
fn index_early(@builtin(global_invocation_id) id: vec3<u32>) {
    let row = size.rows-1u-id.y;
    let width = row_width(row);
    if id.x < width {
        splat(projected(width-1u-id.x,row,width),radius(),vec2(0),2u);
    }
}
@compute @workgroup_size(128)
fn index_tiled(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let width = row_width(id.y);
    let group_start = min(id.x-lane,width-1u);
    let group_end = min(group_start+127u,width-1u);
    let a = projected(group_start,id.y,width);
    let b = projected(group_end,id.y,width);
    let r = radius();
    let lo = vec2<i32>(floor(min(a.xy,b.xy)-r));
    if lane < 64u { atomicStore(&tile_keys[lane],0u); }
    workgroupBarrier();
    if id.x < width {
        // Contributions outside the 8x8 tile still take the global path.
        splat(projected(id.x,id.y,width),r,lo,1u);
    }
    workgroupBarrier();
    if lane < 64u {
        let value = atomicLoad(&tile_keys[lane]);
        let pixel = lo+vec2(i32(lane%8u),i32(lane/8u));
        if value != 0u && address_ok(pixel) {
            atomicMax(&image[u32(pixel.y)*size.width+u32(pixel.x)],value);
        }
    }
}
