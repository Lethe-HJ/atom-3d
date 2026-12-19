#[test]
fn webgpu_shader_is_valid_wgsl() {
    let module = naga::front::wgsl::parse_str(include_str!("../src/scene.wgsl"))
        .expect("WGSL syntax should compile");
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .expect("Shader should validate without optional capabilities");
}

#[test]
fn full_raster_shaders_are_valid_without_optional_features() {
    for source in [
        include_str!("../src/full_raster.wgsl"),
        include_str!("../src/full_grid_raster.wgsl"),
        include_str!("../src/full_index_raster.wgsl"),
        include_str!("../src/full_raster_color.wgsl"),
    ] {
        let module = naga::front::wgsl::parse_str(source).expect("WGSL syntax should compile");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module).expect("shader must use baseline WebGPU");
    }
}
