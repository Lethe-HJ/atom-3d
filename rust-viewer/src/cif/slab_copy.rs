//! Prepare an independent ExtXYZ slab from the current ordered CIF base cell.
//! No view sample, document edit or file system access is involved.
use super::{fail, CellHistory, Error, MAX_FILE_BYTES};
use crate::{
    periodic::PeriodicCell,
    slab_basis::{Slab, SlabRequest},
};
use glam::DVec3;
use std::{collections::HashSet, fmt::Write};

pub(crate) struct SlabCopy {
    pub geometry: Slab,
    pub extxyz: String,
}

/// Only interpret an oxidation number actually declared in a type symbol.
/// A bare element is unknown, not a declaration of zero oxidation state.
fn oxidation(symbol: &str) -> Option<i64> {
    let suffix = symbol.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    if suffix.is_empty() {
        return None;
    }
    let sign = if suffix.contains('-') { -1 } else { 1 };
    let digits = suffix.trim_matches(['+', '-']);
    let n = if digits.is_empty() {
        1
    } else {
        digits.parse().ok()?
    };
    Some(sign * n)
}

pub(crate) fn prepare(history: &CellHistory, request: SlabRequest) -> Result<SlabCopy, Error> {
    let source = history.source();
    if source.has_declared_bond_geometry {
        return Err(fail(
            "slab copy cannot preserve file-declared bond geometry",
        ));
    }
    if source.sites.iter().any(|s| {
        s.disorder_group.is_some()
            || s.disorder_assembly.is_some()
            || (s.occupancy > 0.0 && s.occupancy != 1.0)
    }) {
        return Err(fail("slab copy requires ordered, fully occupied sites"));
    }
    let (basis, images) = history
        .edited()
        .map_or((source.cell, source.images.as_slice()), |edit| {
            (edit.cell().basis(), edit.images())
        });
    let occupied = images
        .iter()
        .filter(|image| source.sites[image.source_site as usize].occupancy > 0.0)
        .count();
    let total = request
        .repeats
        .iter()
        .try_fold(occupied, |n, &r| n.checked_mul(r as usize));
    if !total.is_some_and(|n| n > 0 && n <= 100_000) {
        return Err(fail("slab copy exceeds the 100,000-site limit or is empty"));
    }
    let mut positions = Vec::with_capacity(occupied);
    let mut occupied_images = Vec::with_capacity(occupied);
    let mut unique = HashSet::with_capacity(occupied);
    let mut has_oxidation = false;
    let mut has_unknown = false;
    for (image_index, image) in images.iter().enumerate() {
        let site = &source.sites[image.source_site as usize];
        if site.occupancy == 0.0 {
            continue;
        }
        let wrapped =
            DVec3::from_array(image.fractional.to_array().map(|x| match x.rem_euclid(1.) {
                0. | 1. => 0.,
                y => y,
            }));
        if !wrapped.is_finite() || !unique.insert(wrapped.to_array().map(f64::to_bits)) {
            return Err(fail(
                "slab copy cannot interpret coincident or nonfinite occupied sites",
            ));
        }
        has_oxidation |= oxidation(&site.type_symbol).is_some();
        has_unknown |= oxidation(&site.type_symbol).is_none();
        occupied_images.push(image_index);
        positions.push(wrapped);
    }
    // ExtXYZ's current oxidation column has no missing-value representation.
    // Do not silently map unknown oxidation to 0 or drop the declared values.
    if has_oxidation && has_unknown {
        return Err(fail(
            "slab copy cannot yet mix declared and unknown oxidation states",
        ));
    }
    let mut geometry = request.generate(basis, &positions).map_err(fail)?;
    PeriodicCell::new(geometry.basis)
        .map_err(|_| fail("slab cell exceeds ExtXYZ metric limits"))?;
    let mut out = format!("{}\nLattice=\"", geometry.sites.len());
    let mut first = true;
    for x in geometry.basis.iter().flat_map(|v| v.to_array()) {
        if !first {
            out.push(' ');
        }
        first = false;
        write!(out, "{x:e}").unwrap();
    }
    write!(out, "\" Properties=species:S:1:pos:R:3:id:I:1:cif_type:S:1:source_image:I:1:source_site:I:1:source_operation:I:1:bulk_translation:I:3").unwrap();
    if has_oxidation {
        out.push_str(":oxidation_state:I:1");
    }
    let z = if geometry.pbc[2] { "T" } else { "F" };
    writeln!(
        out,
        " pbc=\"T T {z}\" atom3d_slab_padding={:e} atom3d_slab_nuclear_gap={:e}",
        request.padding, geometry.plane_gap
    )
    .unwrap();
    // Validate the writer's header through the actual reader. This applies
    // the reader's component/range and property constraints before row output.
    crate::extxyz::parse_extxyz_header(out.lines().nth(1).unwrap())
        .map_err(|_| fail("slab header cannot be reopened as ExtXYZ"))?;
    for (i, row) in geometry.sites.iter_mut().enumerate() {
        // Map from occupied subset back to the full expanded base cell.
        row.source_image = occupied_images[row.source_image];
        let image = images[row.source_image];
        let site = &source.sites[image.source_site as usize];
        let [x, y, z] = row.cartesian.to_array();
        if row.cartesian.abs().max_element() > 1e12 {
            return Err(fail("slab Cartesian position exceeds the ExtXYZ range"));
        }
        let [a, b, c] = row.bulk_translation;
        write!(
            out,
            "{} {x:e} {y:e} {z:e} {} {} {} {} {} {a} {b} {c}",
            site.element.symbol(),
            i + 1,
            site.type_symbol,
            row.source_image,
            image.source_site,
            image.operation
        )
        .unwrap();
        if has_oxidation {
            write!(out, " {}", oxidation(&site.type_symbol).unwrap()).unwrap();
        }
        out.push('\n');
        if out.len() > MAX_FILE_BYTES {
            return Err(fail("slab copy exceeds its 32 MiB output limit"));
        }
    }
    Ok(SlabCopy {
        geometry,
        extxyz: out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cif::{CellCoordinates, Parser},
        xyz_stream::XyzStream,
    };
    use std::rc::Rc;

    fn history(rows: &str, extensions: &str) -> CellHistory {
        let content = format!("data_slab\n_cell_length_a 4\n_cell_length_b 4.47213595499958\n_cell_length_c 6\n_cell_angle_alpha 90\n_cell_angle_beta 90\n_cell_angle_gamma 63.43494882292201\n_space_group_IT_number 1\nloop_\n_atom_site_label\n_atom_site_type_symbol\n_atom_site_fract_x\n_atom_site_fract_y\n_atom_site_fract_z\n_atom_site_occupancy\n{rows}\n{extensions}");
        let mut p = Parser::default();
        for bytes in content.as_bytes().chunks(19) {
            p.push(bytes).unwrap();
        }
        CellHistory::new(Rc::new(p.finish().unwrap()))
    }

    fn request(periodic: bool) -> SlabRequest {
        SlabRequest {
            miller: [1, 0, 0],
            repeats: [2, 1, 2],
            termination: -0.25,
            padding: 10.,
            normal_periodic: periodic,
        }
    }

    #[test]
    fn actual_extxyz_parser_round_trips_sites_pbc_type_and_provenance() {
        let h = history(
            "Fe1 Fe2+ .25 .125 .375 1\nO1 O2- .75 .25 .125 1\nVac C .5 .5 .5 0",
            "",
        );
        let original = h.source().images.clone();
        for periodic in [false, true] {
            let copy = prepare(&h, request(periodic)).unwrap();
            let mut parser = XyzStream::extended();
            let mut rows = vec![];
            for chunk in copy.extxyz.as_bytes().chunks(31) {
                parser
                    .feed(chunk, |id, p, e| rows.push((id, p, e)))
                    .unwrap();
            }
            parser.finish(|id, p, e| rows.push((id, p, e))).unwrap();
            let header = parser.header().unwrap();
            assert_eq!(header.pbc, Some([true, true, periodic]));
            assert_eq!(header.lattice, Some(copy.geometry.basis));
            assert_eq!(rows.len(), 8);
            assert_eq!(
                parser.oxidation_signs().unwrap(),
                &[1, 1, 1, 1, -1, -1, -1, -1]
            );
            assert_eq!(header.property("bulk_translation").unwrap().width, 3);
            for (i, (&(_, p, e), site)) in rows.iter().zip(&copy.geometry.sites).enumerate() {
                assert_eq!(p, site.cartesian);
                assert_eq!(
                    e,
                    h.source().sites[h.source().images[site.source_image].source_site as usize]
                        .element
                );
                assert_eq!(parser.source_id(i as u32), Some(i as i64 + 1));
            }
            let data_rows: Vec<_> = copy
                .extxyz
                .lines()
                .skip(2)
                .map(|line| line.split_whitespace().collect::<Vec<_>>())
                .collect();
            assert_eq!(data_rows[0][5], "Fe2+");
            assert_eq!(data_rows[4][5], "O2-");
            assert_eq!(data_rows[0][12], "2");
            assert_eq!(data_rows[4][12], "-2");
        }
        for (a, b) in original.iter().zip(&h.source().images) {
            assert_eq!(a.fractional, b.fractional);
        }
    }

    #[test]
    fn reopened_registry_and_high_index_surface_density() {
        let h = history("C1 C .125 .25 .5 1", "");
        let reopen = |r| {
            let copy = prepare(&h, r).unwrap();
            let mut parser = XyzStream::extended();
            parser.feed(copy.extxyz.as_bytes(), |_, _, _| {}).unwrap();
            parser.finish(|_, _, _| {}).unwrap();
            (parser.header().unwrap().lattice.unwrap(), parser.parsed())
        };
        let r = SlabRequest {
            miller: [2, 3, 5],
            repeats: [1, 1, 1],
            termination: -0.5,
            padding: 0.,
            normal_periodic: true,
        };
        let (a, n) = reopen(r);
        let (b, m) = reopen(SlabRequest {
            repeats: [2, 1, 1],
            ..r
        });
        assert_eq!((n, m), (1, 2));
        let area = a[0].cross(a[1]).length();
        let area2 = b[0].cross(b[1]).length();
        assert!((area - 104.919016388832).abs() < 1e-9);
        assert!((area2 - area * 2.).abs() < 1e-9);
        let (c, _) = reopen(SlabRequest {
            miller: [1, 0, 0],
            ..r
        });
        let mut short = 0;
        for i in -3..=3 {
            for j in -3..=3 {
                for k in -3..=3 {
                    if [i, j, k] != [0; 3]
                        && (c[0] * i as f64 + c[1] * j as f64 + c[2] * k as f64).length() < 3.8
                    {
                        short += 1;
                    }
                }
            }
        }
        assert_eq!(short, 0);
        assert!((c[2] - DVec3::new(4., 0., 0.)).length() < 1e-9);
    }

    #[test]
    fn reads_current_cell_and_refuses_lossy_inputs() {
        let mut h = history("C1 C .25 .25 .25 1", "");
        let initial = prepare(&h, request(false)).unwrap();
        h.apply(
            [8., 4.47213595499958, 6.],
            [90., 90., 63.43494882292201],
            CellCoordinates::KeepFractional,
        )
        .unwrap();
        let edited = prepare(&h, request(false)).unwrap();
        assert!(edited.geometry.projected_height > initial.geometry.projected_height);
        assert!(h.undo());
        assert_eq!(prepare(&h, request(false)).unwrap().extxyz, initial.extxyz);
        for (rows, extra) in [
            ("C1 C .25 .25 .25 .5", ""),
            ("C1 C .25 .25 .25 1\nO1 O .25 .25 .25 1", ""),
            ("Fe1 Fe2+ .25 .25 .25 1\nO1 O .75 .25 .25 1", ""),
            (
                "C1 C .25 .25 .25 1",
                "loop_\n_geom_bond_atom_site_label_1\n_geom_bond_atom_site_label_2\nC1 C1\n",
            ),
        ] {
            assert!(prepare(&history(rows, extra), request(false)).is_err());
        }
    }
}
