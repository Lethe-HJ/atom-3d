#[test]
fn density_wgsl_validates_without_optional_capabilities() {
    let shader = naga::front::wgsl::parse_str(include_str!("../src/density.wgsl")).unwrap();
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&shader)
    .unwrap();
}
