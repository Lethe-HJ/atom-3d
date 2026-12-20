use atom3d_viewer::cif::{Crystal, Parser};
use glam::DVec3;

fn parse(bytes: &[u8], chunk: usize) -> Result<Crystal, atom3d_viewer::cif::Error> {
    let mut p = Parser::default();
    for b in bytes.chunks(chunk) {
        p.push(b)?;
    }
    p.finish()
}
fn source(group: &str, angle: u32, ops: &[&str], rows: &str, occupancy: bool) -> String {
    let mut s=format!("data_test\n_cell_length_a 4\n_cell_length_b 4\n_cell_length_c 6\n_cell_angle_alpha 90\n_cell_angle_beta 90\n_cell_angle_gamma {angle}\n");
    s.push_str(&format!("_space_group_name_H-M_alt '{group}'\n"));
    if !ops.is_empty() {
        s.push_str("loop_\n_space_group_symop_operation_xyz\n");
        for op in ops {
            s.push_str(&format!("'{op}'\n"));
        }
    }
    s.push_str("loop_\n_atom_site_label\n_atom_site_type_symbol\n_atom_site_fract_x\n_atom_site_fract_y\n_atom_site_fract_z\n");
    if occupancy {
        s.push_str("_atom_site_occupancy\n");
    }
    s.push_str(rows);
    s
}

#[test]
fn chunked_atom_loop_and_explicit_shifted_origin() {
    let x = parse(include_bytes!("fixtures/cif-stream-crlf.cif"), 1).unwrap();
    assert_eq!(x.sites.len(), 2);
    assert_eq!(x.sites[0].fractional, DVec3::new(0.125, 0.25, 0.5));
    assert!((x.cartesian(x.sites[0].fractional) - DVec3::new(0.5, 1., 3.)).length() < 1e-12);
    assert_eq!(x.sites[1].fractional, DVec3::new(0.375, 0.5, 0.625));
    let s = parse(include_bytes!("fixtures/cif-shifted-inversion.cif"), 3).unwrap();
    assert_eq!(s.images.len(), 1);
    assert_eq!(s.images[0].fractional, DVec3::new(0.25, 0., 0.));
    assert!(s.file_operations);
}

#[test]
fn screw_with_mixed_axes_and_not_closed_variant() {
    let ops = ["x,y,z", "-y,x-y,z+1/3", "y-x,-x,z+2/3"];
    let data = source("P 31", 120, &ops, "C1 C 0.25 0 0\n", false);
    let x = parse(data.as_bytes(), 7).unwrap();
    assert_eq!(x.images.len(), 3);
    for (actual, expected) in x.images.iter().zip([
        DVec3::new(0.25, 0., 0.),
        DVec3::new(0., 0.25, 1. / 3.),
        DVec3::new(0.75, 0.75, 2. / 3.),
    ]) {
        assert!((actual.fractional - expected).length() < 1e-12);
    }
    let broken = source("P 31", 120, &ops[..2], "C1 C 0.25 0 0\n", false);
    assert!(parse(broken.as_bytes(), 13)
        .unwrap_err()
        .reason
        .contains("closed"));
    let wrong_metric = source("P 31", 90, &ops, "C1 C 0.25 0 0\n", false);
    assert!(parse(wrong_metric.as_bytes(), 13)
        .unwrap_err()
        .reason
        .contains("metric"));
}

#[test]
fn centered_cell_and_closed_but_incomplete_loop() {
    let ops = [
        "x,y,z",
        "x,-y,-z",
        "-x,y,-z",
        "-x,-y,z",
        "x+1/2,y+1/2,z+1/2",
        "x+1/2,-y+1/2,-z+1/2",
        "-x+1/2,y+1/2,-z+1/2",
        "-x+1/2,-y+1/2,z+1/2",
    ];
    let rows = "C1 C .0625 .125 .1875\n";
    let x = parse(source("I 2 2 2", 90, &ops, rows, false).as_bytes(), 13).unwrap();
    assert_eq!(x.images.len(), 8);
    assert_eq!(
        x.images[4].fractional,
        DVec3::new(9. / 16., 10. / 16., 11. / 16.)
    );
    let x = parse(source("I 2 2 2", 90, &ops[..4], rows, false).as_bytes(), 13);
    assert!(x.unwrap_err().reason.contains("centering"));
}

#[test]
fn occupancy_distinguishes_default_zero_and_unknown() {
    let ok = source(
        "P 1",
        90,
        &[],
        "Sn1 Sn .5 .5 .5 .9\nIn1 In .5 .5 .5 .0672\nC1 C .5 0 0 0\n",
        true,
    );
    let x = parse(ok.as_bytes(), 13).unwrap();
    assert_eq!(x.images.len(), 3);
    assert!((x.sites[0].occupancy + x.sites[1].occupancy - 0.9672).abs() < 1e-12);
    assert!(x.sites[0].occupancy_explicit && !x.file_operations);
    assert_eq!(x.sites[2].occupancy, 0.);
    let absent = source("P 1", 90, &[], "C1 C .5 .5 .5\n", false);
    let x = parse(absent.as_bytes(), 13).unwrap();
    assert_eq!(x.sites[0].occupancy, 1.);
    assert!(!x.sites[0].occupancy_explicit);
    for marker in ["?", ".", "'?'", ""] {
        let bad = source("P 1", 90, &[], &format!("C1 C .5 .5 .5 {marker}\n"), true);
        assert!(parse(bad.as_bytes(), 13).is_err(), "{marker}");
    }
}

#[test]
fn bad_stream_is_not_publishable_or_reusable() {
    let mut p = Parser::default();
    assert!(p.push(b"unexpected").is_ok());
    assert!(p.push(b" value").is_err());
    assert!(p.finish().is_err());
    let input = include_bytes!("fixtures/cif-stream-crlf.cif");
    let bad = String::from_utf8_lossy(input).replace("O1 O .375 .5 .625 1", "O1 O .375 .5 .625");
    assert!(parse(bad.as_bytes(), 13)
        .unwrap_err()
        .reason
        .contains("incomplete"));
}

#[test]
#[ignore = "requires independently retrieved public CIF files"]
fn public_cif_oracles() {
    let sn = std::fs::read(std::env::var("ATOM3D_CIF_SN_IN").unwrap()).unwrap();
    let q = std::fs::read(std::env::var("ATOM3D_CIF_QUARTZ").unwrap()).unwrap();
    let x = parse(&sn, 31).unwrap();
    assert_eq!(x.sites.len(), 4);
    assert_eq!(x.operations.len(), 48);
    assert_eq!(x.images.len(), 6);
    assert_eq!(
        x.images
            .iter()
            .filter(|i| x.sites[i.source_site as usize].element.symbol() == "Cl")
            .count(),
        3
    );
    let sn_occ = x.sites.iter().find(|s| s.element.symbol() == "Sn").unwrap();
    let in_occ = x.sites.iter().find(|s| s.element.symbol() == "In").unwrap();
    assert_eq!(sn_occ.occupancy, 0.9);
    assert_eq!(in_occ.occupancy, 0.0672);
    assert_eq!(sn_occ.fractional, in_occ.fractional);
    let x = parse(&q, 61).unwrap();
    assert_eq!(x.images.len(), 9);
    assert_eq!(
        x.images
            .iter()
            .filter(|i| x.sites[i.source_site as usize].element.symbol() == "Si")
            .count(),
        3
    );
}
