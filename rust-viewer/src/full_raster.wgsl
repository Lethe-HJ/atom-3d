// Benchmark-only analytic orthographic raster. Every atom enters the same
// per-pixel depth competition as a billboard. The key packs depth/color so a
// single integer atomic commits the winning sample without a spinlock.
struct Camera {
    view: mat4x4<f32>,
    projection: mat4x4<f32>,
    view_projection: mat4x4<f32>,
    params: vec4<f32>,
    selection: vec4<u32>,
};
struct Atom { position: vec3<f32>, pigment: u32 };
struct FrameSize { width: u32, height: u32, dots: u32, tiled: u32 };
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> size: FrameSize;
@group(0) @binding(2) var<storage, read> atoms: array<Atom>;
@group(0) @binding(3) var<storage, read_write> image: array<atomic<u32>>;
const LOCAL = 512u;
var<workgroup> bounds: array<atomic<i32>,4>;
var<workgroup> scratch: array<atomic<u32>,LOCAL>;

fn projected(point: vec3<f32>) -> vec3<f32> {
    let q = (camera.view_projection * vec4(point,1.0)).xyz;
    return vec3((q.xy * vec2(0.5,-0.5) + 0.5) * vec2(f32(size.width),f32(size.height)),q.z);
}
fn depth_key(depth: f32, pigment: u32, light: f32) -> u32 {
    let z = u32(clamp(1.0-depth,0.0,1.0) * 1048574.0) + 1u;
    return (z << 12u) | (pigment << 8u) | u32(light * 255.0 + 0.5);
}
@compute @workgroup_size(128)
fn splat(@builtin(global_invocation_id) invocation: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let has_atom = invocation.x < arrayLength(&atoms);
    var p = vec3(0.0);
    var pigment = 0u;
    if has_atom {
        let atom = atoms[invocation.x];
        p = projected(atom.position);
        pigment = atom.pigment >> 24u;
    }
    let rx = abs(camera.projection[0].x * camera.params.x) * (f32(size.width) * 0.5);
    let ry = abs(camera.projection[1].y * camera.params.x) * (f32(size.height) * 0.5);
    let radius = vec2(rx,ry);
    let top = vec2<i32>(floor(p.xy - radius));
    let bottom = vec2<i32>(floor(p.xy + radius));
    let dim = vec2<i32>(i32(size.width),i32(size.height));
    let lo = max(top,vec2(0));
    let hi = min(bottom,dim-vec2(1));
    if size.dots != 0u {
        let pixel = vec2<i32>(floor(p.xy));
        if has_atom && all(pixel >= vec2(0)) && all(pixel < dim) {
            atomicMax(&image[u32(pixel.y)*size.width + u32(pixel.x)],depth_key(p.z,pigment,1.0));
        }
        return;
    }

    var group_lo = vec2(0);
    var group_size = vec2(0);
    var tile = false;
    let covered = has_atom && all(lo <= hi);
    if size.tiled != 0u {
        if lane == 0u {
            atomicStore(&bounds[0],dim.x);
            atomicStore(&bounds[1],dim.y);
            atomicStore(&bounds[2],-1);
            atomicStore(&bounds[3],-1);
        }
        workgroupBarrier();
        if covered {
            atomicMin(&bounds[0],lo.x);
            atomicMin(&bounds[1],lo.y);
            atomicMax(&bounds[2],hi.x);
            atomicMax(&bounds[3],hi.y);
        }
        workgroupBarrier();
        // Read bounds after the group has finished its reduction.
        group_lo = vec2(atomicLoad(&bounds[0]),atomicLoad(&bounds[1]));
        let group_hi = vec2(atomicLoad(&bounds[2]),atomicLoad(&bounds[3]));
        group_size = group_hi - group_lo + vec2(1);
        let area = group_size.x * group_size.y;
        tile = all(group_size > vec2(0)) && area <= i32(LOCAL);
        if tile {
            for (var i = lane; i < u32(area); i += 128u) {
                atomicStore(&scratch[i],0u);
            }
        }
        workgroupBarrier();
    }
    let inv_radius = 1.0 / radius;
    let depth_delta = camera.projection[2].z * camera.params.x;
    let light_dir = normalize(vec3(-0.6,0.9,1.6));
    if covered {
        for(var y=lo.y; y<=hi.y; y++){
            let plane_y = (p.y-f32(y)-0.5)*inv_radius.y;
            for(var x=lo.x; x<=hi.x; x++){
                let plane_x = (f32(x)+0.5-p.x)*inv_radius.x;
                let r2 = plane_x*plane_x + plane_y*plane_y;
                if r2 <= 1.0 {
                    let nz = sqrt(max(0.0,1.0-r2));
                    let shade = 0.37 + 0.63 * max(0.0,dot(vec3(plane_x,plane_y,nz),light_dir));
                    let key = depth_key(p.z+depth_delta*nz,pigment,shade);
                    if tile {
                        atomicMax(&scratch[u32((y-group_lo.y)*group_size.x + x-group_lo.x)],key);
                    } else {
                        atomicMax(&image[u32(y)*size.width + u32(x)],key);
                    }
                }
            }
        }
    }
    if size.tiled != 0u {
        workgroupBarrier();
        if tile {
            let w = u32(group_size.x);
            for (var i=lane; i<u32(group_size.x*group_size.y); i+=128u) {
                let key = atomicLoad(&scratch[i]);
                if key != 0u {
                    let pos = group_lo+vec2(i32(i%w),i32(i/w));
                    atomicMax(&image[u32(pos.y)*size.width+u32(pos.x)],key);
                }
            }
        }
    }
}
