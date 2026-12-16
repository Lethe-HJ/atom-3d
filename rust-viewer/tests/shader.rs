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
