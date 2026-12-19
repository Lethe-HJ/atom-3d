// Each invocation decodes/project its exact planar grid site. Apply the
// analytic sphere coverage/depth/light rules to every relevant pixel center.
// Depth rejection only avoids shading a fragment that cannot win the max.
struct Camera {
    view: mat4x4<f32>,
    projection: mat4x4<f32>,
    view_projection: mat4x4<f32>,
    params: vec4<f32>,
    selection: vec4<u32>,
};
struct FrameSize { width: u32, height: u32, early: u32, unused: u32 };
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> size: FrameSize;
@group(0) @binding(2) var<storage,read> atoms: array<u32>;
@group(0) @binding(3) var<storage,read_write> image: array<atomic<u32>>;

fn key_z(z: f32) -> u32 {
    return u32(clamp(1.0-z,0.0,1.0) * 1048574.0) + 1u;
}

fn sample_sphere(pixel: vec2<i32>, normal_xy: vec2<f32>, q: f32, dz: f32, best: u32) {
    let r2 = dot(normal_xy, normal_xy);
    if r2 > 1.0 || any(pixel < vec2(0)) || any(pixel >= vec2(i32(size.width),i32(size.height))) {
        return;
    }
    let at = u32(pixel.y)*size.width + u32(pixel.x);
    var current = 0u;
    if size.early != 0u {
        current = atomicLoad(&image[at]) >> 12u;
        if current > best {
            return;
        }
    }
    let nz = sqrt(max(0.0,1.0-r2));
    let z = key_z(q + dz*nz);
    if z < current {
        return;
    }
    let shade = 0.37 + 0.63 * max(0.0, dot(vec3(normal_xy,nz), normalize(vec3(-0.6,0.9,1.6))));
    atomicMax(&image[at], (z << 12u) | (2u << 8u) | u32(shade*255.0 + 0.5));
}

fn raster_xyz(xyz: vec3<f32>) {
    let q = (camera.view_projection * vec4(xyz * camera.params.z, 1.0)).xyz;
    let half_size = 0.5 * vec2(f32(size.width), f32(size.height));
    let p = (q.xy * vec2(0.5,-0.5) + 0.5) * vec2(f32(size.width), f32(size.height));
    let radius = abs(vec2(camera.projection[0].x, camera.projection[1].y) * camera.params.x) * half_size;
    let dz = camera.projection[2].z * camera.params.x;
    let best = key_z(q.z + min(0.0, dz));
    let inv = 1.0 / radius;
    if all(radius < vec2(1.0)) {
        // The only possible samples are the two centers bracketing each axis.
        // Strictly less than 1 avoids the inclusive exactly-one-pixel tie.
        let base = vec2<i32>(floor(p - 0.5));
        let uv = (vec2<f32>(base) + 0.5 - p) * (inv*vec2(1.0,-1.0));
        sample_sphere(base, uv, q.z, dz, best);
        sample_sphere(base+vec2(1,0), uv+vec2(inv.x,0), q.z, dz, best);
        sample_sphere(base+vec2(0,1), uv-vec2(0,inv.y), q.z, dz, best);
        sample_sphere(base+vec2(1), uv+vec2(inv.x,-inv.y), q.z, dz, best);
    } else {
        let lo = max(vec2<i32>(floor(p - radius)),vec2(0));
        let hi = min(vec2<i32>(floor(p + radius)),vec2(i32(size.width),i32(size.height))-1);
        for(var row=lo.y; row<=hi.y; row++) {
            for(var col=lo.x; col<=hi.x; col++) {
                let pixel = vec2(col,row);
                let uv = (vec2<f32>(pixel)+0.5-p) * (inv*vec2(1.0,-1.0));
                sample_sphere(pixel,uv,q.z,dz,best);
            }
        }
    }
}

@compute @workgroup_size(128)
fn grid_splat(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= arrayLength(&atoms) { return; }
    let coord = atoms[id.x];
    let x = f32(bitcast<i32>(coord << 16u) >> 16);
    let y = f32(bitcast<i32>(coord) >> 16);
    raster_xyz(vec3(x,y,0.0));
}

fn sign_extend_i16(bits: u32) -> f32 {
    return f32(bitcast<i32>(bits << 16u) >> 16);
}

// All three components come from the uploaded Int16 XYZ buffer, even Z.
// Two u32 GPU loads recover a 6-byte record without quantizing it further.
@compute @workgroup_size(128)
fn grid_xyz_splat(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= arrayLength(&atoms)*2u/3u { return; }
    let first = atoms[id.x*3u/2u];
    let second = atoms[id.x*3u/2u+1u];
    let odd = id.x % 2u != 0u;
    let x = sign_extend_i16(select(first,first>>16u,odd));
    let y = sign_extend_i16(select(first>>16u,second,odd));
    let z = sign_extend_i16(select(second,second>>16u,odd));
    raster_xyz(vec3(x,y,z));
}
