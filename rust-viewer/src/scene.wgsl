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
    @location(4) @interpolate(flat) radius: f32,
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
    out.radius = camera.params.x;
    if camera.params.w > 0.0 {
        out.radius = round(color.a * 255.0) * 0.01 * camera.params.w;
    }
    out.clip = camera.projection * vec4(out.center + vec3(out.plane * out.radius, 0.0), 1.0);
    out.color = select(color.rgb, vec3(0.70, 0.78, 0.84), camera.selection.y == 1u);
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
    let point = sprite.center + normal * sprite.radius;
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
    @location(3) along: f32,
    @location(4) @interpolate(flat) half_width: f32,
    @location(5) @interpolate(flat) dashed: u32,
};

// Matches Rust's 16-byte Instance: position is shared with the atom vertex data.
struct AtomStorage {
    pos: vec3<f32>,
    packed_color: u32,
};
@group(1) @binding(0) var<storage, read> bond_atoms: array<AtomStorage>;

fn empty_bond() -> BondSprite {
    return BondSprite(vec4(0.0, 0.0, 0.0, 1.0), 0.0, vec3(0.0), vec2(0.0), 0.0, 0.0, 0u);
}

@vertex fn indexed_bonds_vs(
    @builtin(vertex_index) vertex: u32,
    @location(0) edge: vec2<u32>,
) -> BondSprite {
    let first = edge.x;
    let second = edge.y & 0x1fffffffu;
    let order = edge.y >> 29u;
    if first >= arrayLength(&bond_atoms) || second >= arrayLength(&bond_atoms) {
        return empty_bond();
    }
    return make_bond(vertex, bond_atoms[first].pos, bond_atoms[second].pos, order);
}

fn make_bond(vertex: u32, first: vec3<f32>, second: vec3<f32>, order: u32) -> BondSprite {
    let corners = array<vec2<f32>, 6>(
        vec2(0.0, -1.0), vec2(1.0, -1.0), vec2(0.0, 1.0),
        vec2(0.0, 1.0), vec2(1.0, -1.0), vec2(1.0, 1.0),
    );
    let a = (camera.view * vec4(first, 1.0)).xyz;
    let b = (camera.view * vec4(second, 1.0)).xyz;
    let axis = (b-a).xy;
    let lane = vertex / 6u;
    let lanes = select(order, 2u, order == 4u);
    let length_squared = dot(axis, axis);
    // An unused lane or an exactly end-on bond emits a degenerate triangle.
    if lane >= lanes || length_squared < 1e-20 {
        return empty_bond();
    }
    let perpendicular = vec2(-axis.y, axis.x) * inverseSqrt(length_squared);
    let corner = corners[vertex % 6u];
    let centered_lane = f32(lane) - 0.5 * f32(lanes - 1u);
    let half_width = camera.params.z * select(0.125, 0.23, lanes == 1u);
    let lane_shift = centered_lane * camera.params.z * 0.46;
    let point = mix(a, b, corner.x) + vec3(perpendicular * (lane_shift + corner.y * half_width), 0.0);
    let dashed = select(0u, 1u, order == 4u && lane == 1u);
    return BondSprite(camera.projection * vec4(point, 1.0), corner.y, point, perpendicular,
                      corner.x, half_width, dashed);
}

@fragment fn bonds_fs(sprite: BondSprite) -> SpherePixel {
    if sprite.dashed == 1u && abs(fract(sprite.along * 7.0 + 0.5) - 0.5) > 0.29 {
        discard;
    }
    let front = sqrt(max(0.0, 1.0 - sprite.side * sprite.side));
    let normal = vec3(sprite.normal_xy * sprite.side, front);
    let light = normalize(vec3(-0.6, 0.9, 1.6));
    let shade = 0.38 + 0.62 * max(0.0, dot(normal, light));
    let point = sprite.point + vec3(0.0, 0.0, front * sprite.half_width);
    let clip = camera.projection * vec4(point, 1.0);
    return SpherePixel(vec4(vec3(0.68, 0.76, 0.86) * shade, 1.0), clamp(clip.z / clip.w, 0.0, 1.0));
}
