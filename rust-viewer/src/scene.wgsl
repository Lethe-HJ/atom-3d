struct Camera {
    view: mat4x4<f32>,
    projection: mat4x4<f32>,
    params: vec4<f32>,
    selection: vec4<u32>,
};
@group(0) @binding(0) var<uniform> camera: Camera;

struct Sprite {
    @builtin(position) clip: vec4<f32>,
    @location(0) plane: vec2<f32>,
    @location(1) center: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) @interpolate(flat) selected: u32,
};

@vertex fn atoms_vs(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) index: u32,
    @location(0) point: vec3<f32>,
    @location(1) color: vec4<f32>,
) -> Sprite {
    let corners = array<vec2<f32>, 6>(
        vec2(-1.0,-1.0), vec2(1.0,-1.0), vec2(-1.0,1.0),
        vec2(-1.0,1.0), vec2(1.0,-1.0), vec2(1.0,1.0),
    );
    var out: Sprite;
    out.plane = corners[vertex];
    out.center = (camera.view * vec4(point, 1.0)).xyz;
    out.clip = camera.projection * vec4(out.center + vec3(out.plane * camera.params.x, 0.0), 1.0);
    out.color = color.rgb;
    out.selected = select(0u, 1u, index == camera.selection.x);
    return out;
}

struct SpherePixel {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

@fragment fn atoms_fs(sprite: Sprite) -> SpherePixel {
    let r2 = dot(sprite.plane, sprite.plane);
    if r2 > 1.0 { discard; }
    let normal = vec3(sprite.plane, sqrt(max(0.0, 1.0-r2)));
    let light = normalize(vec3(-0.6, 0.9, 1.6));
    let shade = 0.37 + 0.63 * max(0.0, dot(normal, light));
    let point = sprite.center + normal * camera.params.x;
    let depth = camera.projection * vec4(point, 1.0);
    var color = sprite.color * shade;
    if sprite.selected == 1u && r2 > 0.70 {
        color = vec3(0.40, 1.00, 0.86);
    }
    return SpherePixel(vec4(color, 1.0), depth.z/depth.w);
}

@vertex fn cell_vs(@location(0) point: vec3<f32>) -> @builtin(position) vec4<f32> {
    return camera.projection * camera.view * vec4(point, 1.0);
}
@fragment fn cell_fs() -> @location(0) vec4<f32> {
    return vec4(0.32, 0.48, 0.58, 1.0);
}
