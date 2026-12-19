struct FrameSize { width: u32, height: u32, dots: u32, tiled: u32 };
@group(0) @binding(0) var<uniform> size: FrameSize;
@group(0) @binding(1) var<storage, read> image: array<u32>;
@vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array(vec2(-1.0,-1.0),vec2(3.0,-1.0),vec2(-1.0,3.0));
    return vec4(p[i],0.0,1.0);
}
@fragment fn fragment(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let key = image[u32(p.y)*size.width+u32(p.x)];
    if key == 0u { return vec4(0.035,0.055,0.08,1.0); }
    let colors = array(
        vec3(97.0,198.0,209.0),vec3(220.0,230.0,240.0),vec3(133.0,157.0,177.0),
        vec3(89.0,149.0,254.0),vec3(245.0,91.0,97.0),vec3(245.0,170.0,72.0),
        vec3(184.0,133.0,253.0),vec3(232.0,128.0,74.0),vec3(99.0,217.0,146.0),
        vec3(234.0,213.0,95.0));
    let c = colors[min((key>>8u)&15u,9u)] * (f32(key&255u)/(255.0*255.0));
    return vec4(c,1.0);
}
