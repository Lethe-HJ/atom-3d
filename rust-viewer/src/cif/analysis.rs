//! Read-only, bounded handoff from a full edited/imported CIF base cell
//! to a crystallographic solver. Never derive symmetry from a draw snapshot.
use super::{fail, CellHistory, Error};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub(super) const MAX_ANALYSIS_IMAGES: usize = 8_192;

#[derive(Deserialize, Serialize)]
pub(super) struct SolverLattice {
    pub(super) basis: [f64; 9],
}

#[derive(Deserialize, Serialize)]
pub(super) struct SolverCell {
    pub(super) lattice: SolverLattice,
    pub(super) positions: Vec<[f64; 3]>,
    pub(super) numbers: Vec<u32>,
}

pub(super) struct OrderedInput {
    pub(super) cell: SolverCell,
    pub(super) types: Vec<String>,
}

/// Moyo uses positive site-identity classes, not a periodic-table lookup.
/// Distinct accepted CIF type tokens (including declared ionic charge) stay
/// distinct. Different spellings may conservatively split a class.
pub(super) fn ordered_base(history: &CellHistory) -> Result<OrderedInput, Error> {
    let source = history.source();
    let (basis, images) = history
        .edited()
        .map_or((source.cell, source.images.as_slice()), |edit| {
            (edit.cell().basis(), edit.images())
        });
    if images.len() > MAX_ANALYSIS_IMAGES {
        return Err(fail(
            "symmetry analysis is limited to 8192 expanded base-cell sites",
        ));
    }
    if source.sites.iter().any(|s| {
        s.disorder_group.is_some()
            || s.disorder_assembly.is_some()
            || (s.occupancy > 0.0 && s.occupancy != 1.0)
    }) {
        return Err(fail(
            "symmetry analysis requires an ordered cell without partial occupancy",
        ));
    }

    let [a, b, c] = basis;
    let lattice = SolverLattice {
        // Column-wise Cartesian lattice vectors; this is not a transpose.
        basis: [a.x, a.y, a.z, b.x, b.y, b.z, c.x, c.y, c.z],
    };
    let mut classes = HashMap::new();
    let mut types = Vec::new();
    let mut unique = HashSet::with_capacity(images.len());
    let mut positions = Vec::with_capacity(images.len());
    let mut numbers = Vec::with_capacity(images.len());
    for image in images {
        let site = source
            .sites
            .get(image.source_site as usize)
            .ok_or_else(|| fail("invalid source-site index in symmetry input"))?;
        if site.occupancy == 0.0 {
            continue;
        }
        if !image.fractional.is_finite() {
            return Err(fail("nonfinite fractional position in symmetry input"));
        }
        let p = image.fractional.to_array().map(|x| {
            let wrapped = x.rem_euclid(1.0);
            // A tiny negative may round to 1; normalize and collapse signed zero.
            if wrapped == 0.0 || wrapped == 1.0 {
                0.0
            } else {
                wrapped
            }
        });
        if !unique.insert(p.map(f64::to_bits)) {
            return Err(fail(
                "symmetry analysis cannot interpret coincident occupied sites",
            ));
        }
        let next = classes.len() as u32 + 1;
        let id = *classes
            .entry(site.type_symbol.to_ascii_lowercase())
            .or_insert_with(|| {
                types.push(site.type_symbol.clone());
                next
            });
        positions.push(p);
        numbers.push(id);
    }
    if positions.is_empty() {
        return Err(fail("symmetry analysis requires occupied sites"));
    }
    Ok(OrderedInput {
        cell: SolverCell {
            lattice,
            positions,
            numbers,
        },
        types,
    })
}

pub(crate) fn ordered_base_json(history: &CellHistory) -> Result<String, Error> {
    serde_json::to_string(&ordered_base(history)?.cell)
        .map_err(|_| fail("could not encode symmetry input"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cif::{CellCoordinates, Parser};
    use serde_json::Value;
    use std::rc::Rc;

    fn history(rows: &str, extras: &str) -> CellHistory {
        let input = format!(
            "data_cell\n_cell_length_a 4\n_cell_length_b 5\n_cell_length_c 6\n\
             _cell_angle_alpha 90\n_cell_angle_beta 90\n_cell_angle_gamma 60\n_space_group_IT_number 1\n\
             loop_\n_atom_site_label\n_atom_site_type_symbol\n_atom_site_fract_x\n\
             _atom_site_fract_y\n_atom_site_fract_z\n_atom_site_occupancy\n{extras}{rows}"
        );
        let mut parser = Parser::default();
        parser.push(input.as_bytes()).unwrap();
        CellHistory::new(Rc::new(parser.finish().unwrap()))
    }

    #[test]
    fn ordered_chemistry_and_current_geometry_without_mutating_source() {
        let mut h = history(
            "a Fe2+ .25 0 0 1\nb Fe3+ 0 .25 0 1\nc Fe2+ 0 0 .25 1\nd O 0 0 0 0\n",
            "",
        );
        let initial = ordered_base_json(&h).unwrap();
        let v: Value = serde_json::from_str(&initial).unwrap();
        assert_eq!(v["positions"].as_array().unwrap().len(), 3);
        assert_eq!(v["numbers"], serde_json::json!([1, 2, 1]));
        let b = &v["lattice"]["basis"];
        assert_eq!(b[0].as_f64(), Some(4.0));
        assert_eq!(b[1].as_f64(), Some(0.0));
        assert!((b[3].as_f64().unwrap() - 2.5).abs() < 1e-12);
        let source = h.source().images[0];
        assert!(h
            .apply(
                [8., 5., 6.],
                [90., 90., 60.],
                CellCoordinates::KeepCartesian
            )
            .unwrap());
        let edited: Value = serde_json::from_str(&ordered_base_json(&h).unwrap()).unwrap();
        assert_eq!(edited["lattice"]["basis"][0].as_f64(), Some(8.0));
        assert_eq!(edited["positions"][0][0].as_f64(), Some(0.125));
        assert_eq!(h.source().images[0].fractional, source.fractional);
        assert!(h.undo());
        assert_eq!(ordered_base_json(&h).unwrap(), initial);
    }

    #[test]
    fn expanded_orbit_not_asymmetric_unit() {
        let mut parser = Parser::default();
        parser.push(b"data_orbit\n_cell_length_a 4\n_cell_length_b 4\n_cell_length_c 4\n_cell_angle_alpha 90\n_cell_angle_beta 90\n_cell_angle_gamma 90\nloop_\n_space_group_symop_operation_xyz\n'x,y,z'\n'-x,-y,-z'\nloop_\n_atom_site_label\n_atom_site_type_symbol\n_atom_site_fract_x\n_atom_site_fract_y\n_atom_site_fract_z\nC C .125 .25 .375\n").unwrap();
        let h = CellHistory::new(Rc::new(parser.finish().unwrap()));
        assert_eq!(h.source().sites.len(), 1);
        let v: Value = serde_json::from_str(&ordered_base_json(&h).unwrap()).unwrap();
        assert_eq!(
            v["positions"],
            serde_json::json!([[0.125, 0.25, 0.375], [0.875, 0.75, 0.625]])
        );
    }

    #[test]
    fn refuses_ambiguity_and_oversized_cells() {
        let p = history("a C 0 0 0 .5\n", "");
        assert!(ordered_base_json(&p)
            .unwrap_err()
            .reason
            .contains("partial occupancy"));
        let d = history("a C 0 0 0 1 1\n", "_atom_site_disorder_group\n");
        assert!(ordered_base_json(&d)
            .unwrap_err()
            .reason
            .contains("ordered cell"));
        let c = history("a C 0 0 0 1\nb O 1 0 0 1\n", "");
        assert!(ordered_base_json(&c)
            .unwrap_err()
            .reason
            .contains("coincident"));
        let z = history("a C 0 0 0 0\n", "");
        assert!(ordered_base_json(&z)
            .unwrap_err()
            .reason
            .contains("requires occupied"));
        let rows: String = (0..=MAX_ANALYSIS_IMAGES)
            .map(|i| {
                format!(
                    "C{i} C {:.8} 0 0 1\n",
                    i as f64 / (MAX_ANALYSIS_IMAGES + 1) as f64
                )
            })
            .collect();
        let large = history(&rows, "");
        assert!(ordered_base_json(&large)
            .unwrap_err()
            .reason
            .contains("8192"));
    }
}
