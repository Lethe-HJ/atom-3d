struct Camera {
    view: mat4x4<f32>,
    projection: mat4x4<f32>,
    view_projection: mat4x4<f32>,
    params: vec4<f32>,
    selection: vec4<u32>,
};
@group(0) @binding(0) var<uniform> camera: Camera;

struct SurfaceVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
};

@vertex fn density_vs(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
) -> SurfaceVertex {
    return SurfaceVertex(
        camera.projection * camera.view * vec4(position, 1.0),
        (camera.view * vec4(normal, 0.0)).xyz,
    );
}

@fragment fn density_depth_fs() -> @location(0) vec4<f32> {
    return vec4(0.0);
}

@fragment fn density_fs(surface: SurfaceVertex) -> @location(0) vec4<f32> {
    let n = surface.normal * inverseSqrt(max(dot(surface.normal, surface.normal), 1e-12));
    // Continuous two-sided lighting: no abrupt flip at grazing angles.
    let light = normalize(vec3(-0.4, 0.6, 1.0));
    let shade = 0.30 + 0.70 * abs(dot(n, light));
    return vec4(vec3(0.16, 0.82, 0.67) * shade, camera.params.y);
}
