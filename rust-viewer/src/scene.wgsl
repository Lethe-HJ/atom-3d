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

struct BondSprite {
    @builtin(position) clip: vec4<f32>,
    @location(0) side: f32,
    @location(1) point: vec3<f32>,
    @location(2) @interpolate(flat) normal_xy: vec2<f32>,
};

@vertex fn bonds_vs(
    @builtin(vertex_index) vertex: u32,
    @location(0) first: vec3<f32>,
    @location(1) second: vec3<f32>,
) -> BondSprite {
    let corners = array<vec2<f32>, 6>(
        vec2(0.0, -1.0), vec2(1.0, -1.0), vec2(0.0, 1.0),
        vec2(0.0, 1.0), vec2(1.0, -1.0), vec2(1.0, 1.0),
    );
    let a = (camera.view * vec4(first, 1.0)).xyz;
    let b = (camera.view * vec4(second, 1.0)).xyz;
    let axis = (b-a).xy;
    // End-on bonds project to zero length and are covered by the front atom.
    let perpendicular = vec2(-axis.y, axis.x) * inverseSqrt(max(dot(axis, axis), 1e-20));
    let corner = corners[vertex];
    let point = mix(a, b, corner.x) + vec3(perpendicular * corner.y * camera.params.x * 0.23, 0.0);
    return BondSprite(camera.projection * vec4(point, 1.0), corner.y, point, perpendicular);
}

@fragment fn bonds_fs(sprite: BondSprite) -> SpherePixel {
    let front = sqrt(max(0.0, 1.0 - sprite.side * sprite.side));
    let normal = vec3(sprite.normal_xy * sprite.side, front);
    let light = normalize(vec3(-0.6, 0.9, 1.6));
    let shade = 0.38 + 0.62 * max(0.0, dot(normal, light));
    let point = sprite.point + vec3(0.0, 0.0, front * camera.params.x * 0.23);
    let clip = camera.projection * vec4(point, 1.0);
    return SpherePixel(vec4(vec3(0.68, 0.76, 0.86) * shade, 1.0), clamp(clip.z / clip.w, 0.0, 1.0));
}
