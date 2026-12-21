//! Convert an explicit solver result to a separate P1 CIF, never an edit.
//! Solver refinement and CIF orientation normalization are distinct operations.
use super::{
    analysis::{ordered_base, SolverCell},
    basis_from_parameters, fail, type_element, CellHistory, Error, MAX_FILE_BYTES, MAX_SITES,
};
use crate::periodic::PeriodicCell;
use glam::DMat3;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fmt::Write};

const MAX_SOLVER_RESULT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Refined {
    kind: Variant,
    number: u16,
    tolerance: f64,
    cell: SolverCell,
    /// Maps standardized fractional basis onto input fractional basis before
    /// refinement. Use its determinant, not the refined volume, for cell count.
    linear: [f64; 9],
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Variant {
    Conventional,
    Primitive,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopyReport {
    kind: Variant,
    number: u16,
    tolerance: f64,
    source_sites: usize,
    derived_sites: usize,
    source_volume: f64,
    derived_volume: f64,
    volume_change_per_site_percent: f64,
    cif: String,
}

fn relative_close(a: f64, b: f64, relative: f64) -> bool {
    a.is_finite() && b.is_finite() && (a - b).abs() <= relative * a.abs().max(b.abs())
}

fn canonical_cell(basis: DMat3) -> Result<([f64; 3], [f64; 3], f64), Error> {
    let columns = [basis.x_axis, basis.y_axis, basis.z_axis];
    if !basis.is_finite() || basis.determinant() <= 0.0 {
        return Err(fail("refined cell is not finite and right-handed"));
    }
    let (lengths, angles, volume) = PeriodicCell::new(columns)
        .ok()
        .and_then(|c| c.parameters())
        .ok_or_else(|| fail("refined cell has invalid lattice parameters"))?;
    let [a, b, c] = basis_from_parameters(lengths, angles)?;
    let canonical = DMat3::from_cols(a, b, c);
    // By metric equivalence a right-handed frame differs only by a proper
    // Cartesian rotation. Reject numerically unstable reconstruction.
    let rotation = canonical * basis.inverse();
    if !relative_close(rotation.determinant(), 1.0, 1e-9)
        || (rotation.transpose() * rotation - DMat3::IDENTITY)
            .to_cols_array()
            .iter()
            .any(|x| !x.is_finite() || x.abs() > 1e-9)
    {
        return Err(fail(
            "refined CIF basis cannot be represented by a proper rotation",
        ));
    }
    Ok((lengths, angles, volume))
}

fn composition(numbers: &[u32], n: usize) -> Result<Vec<usize>, Error> {
    let mut counts = vec![0; n];
    for &id in numbers {
        let count = id
            .checked_sub(1)
            .and_then(|id| counts.get_mut(id as usize))
            .ok_or_else(|| fail("refined cell contains an unknown chemistry class"))?;
        *count += 1;
    }
    Ok(counts)
}

pub(crate) fn prepare(history: &CellHistory, json: &str) -> Result<String, Error> {
    if json.len() > MAX_SOLVER_RESULT_BYTES {
        return Err(fail("standardized cell exceeds the solver result budget"));
    }
    if history.source().has_declared_bond_geometry {
        return Err(fail(
            "standardized copy cannot preserve file-declared bond geometry",
        ));
    }
    let input = ordered_base(history)?;
    let refined: Refined =
        serde_json::from_str(json).map_err(|_| fail("invalid standardized cell result"))?;
    let Refined {
        kind,
        number,
        tolerance,
        cell,
        linear,
    } = refined;
    let n0 = input.cell.numbers.len();
    let n1 = cell.numbers.len();
    if !(1..=230).contains(&number)
        || !tolerance.is_finite()
        || tolerance <= 0.0
        || tolerance > 1.0
        || n1 == 0
        || n1 > MAX_SITES
        || cell.positions.len() != n1
    {
        return Err(fail("standardized cell has invalid result metadata"));
    }
    let reference_factor = DMat3::from_cols_array(&linear).determinant();
    if !relative_close(reference_factor, n1 as f64 / n0 as f64, 1e-9) {
        return Err(fail(
            "standardized transform disagrees with the site count ratio",
        ));
    }
    let input_counts = composition(&input.cell.numbers, input.types.len())?;
    let output_counts = composition(&cell.numbers, input.types.len())?;
    if input_counts
        .iter()
        .zip(&output_counts)
        .any(|(&a, &b)| (a as u64) * (n1 as u64) != (b as u64) * (n0 as u64))
    {
        return Err(fail(
            "standardized cell changes the relative chemistry counts",
        ));
    }
    let (lengths, angles, volume) = canonical_cell(DMat3::from_cols_array(&cell.lattice.basis))?;
    let source_volume = DMat3::from_cols_array(&input.cell.lattice.basis).determinant();
    let volume_change_per_site_percent =
        ((volume / n1 as f64) / (source_volume / n0 as f64) - 1.0) * 100.0;
    if source_volume <= 0.0 || !volume_change_per_site_percent.is_finite() {
        return Err(fail("standardized cell has invalid volume change"));
    }
    let variant = match kind {
        Variant::Conventional => "conventional",
        Variant::Primitive => "primitive",
    };
    let [a, b, c] = lengths;
    let [alpha, beta, gamma] = angles;
    let mut cif = format!(
        "data_atom3d_standardized\n# Refined {variant} copy. Lattice and positions may differ from the source.\n\
         # Computed space-group number {number}; solver tolerance {tolerance:e} angstrom.\n\
         # Exported as explicit P 1 sites; the computed number is provenance only.\n\
         _cell_length_a {a:e}\n_cell_length_b {b:e}\n_cell_length_c {c:e}\n\
         _cell_angle_alpha {alpha:e}\n_cell_angle_beta {beta:e}\n_cell_angle_gamma {gamma:e}\n\
         _space_group_name_H-M_alt 'P 1'\n_space_group_IT_number 1\n\
         loop_\n_atom_site_label\n_atom_site_type_symbol\n_atom_site_fract_x\n\
         _atom_site_fract_y\n_atom_site_fract_z\n_atom_site_occupancy\n"
    );
    let mut unique = HashSet::with_capacity(n1);
    for (index, (p, &id)) in cell.positions.into_iter().zip(&cell.numbers).enumerate() {
        if !p.iter().all(|x| x.is_finite() && x.abs() <= 1e6) {
            return Err(fail("standardized cell has invalid fractional coordinates"));
        }
        // A lattice translation only; the solver's origin shift has already
        // been applied to the returned coordinates in this basis.
        let p = p.map(|x| match x.rem_euclid(1.0) {
            0.0 | 1.0 => 0.0,
            y => y,
        });
        if !unique.insert(p.map(f64::to_bits)) {
            return Err(fail("standardized cell contains coincident occupied sites"));
        }
        let symbol = &input.types[id as usize - 1];
        let element = type_element(symbol).ok_or_else(|| fail("invalid input type token"))?;
        let [x, y, z] = p;
        writeln!(
            cif,
            "{}{} {symbol} {x:e} {y:e} {z:e} 1",
            element.symbol(),
            index + 1
        )
        .expect("String writes are infallible");
        if cif.len() > MAX_FILE_BYTES {
            return Err(fail("standardized CIF exceeds the reopen byte limit"));
        }
    }
    serde_json::to_string(&CopyReport {
        kind,
        number,
        tolerance,
        source_sites: n0,
        derived_sites: n1,
        source_volume,
        derived_volume: volume,
        volume_change_per_site_percent,
        cif,
    })
    .map_err(|_| fail("could not encode the standardized copy"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cif::Parser;
    use glam::DVec3;
    use std::rc::Rc;

    const REF: [f64; 9] = [1., 0., 0., 0., 1., 0., 0., 0., 1.];

    fn case(rows: &str, bond: bool) -> CellHistory {
        let input = format!(
            "data_source\n_cell_length_a 4\n_cell_length_b 5\n_cell_length_c 6\n\
            _cell_angle_alpha 90\n_cell_angle_beta 90\n_cell_angle_gamma 90\n\
            _space_group_IT_number 1\nloop_\n_atom_site_label\n_atom_site_type_symbol\n\
            _atom_site_fract_x\n_atom_site_fract_y\n_atom_site_fract_z\n{rows}{}",
            if bond {
                "loop_\n_geom_bond_atom_site_label_1\n_geom_bond_atom_site_label_2\na b\n"
            } else {
                ""
            }
        );
        CellHistory::new(Rc::new(parse(&input)))
    }

    fn parse(text: &str) -> crate::cif::Crystal {
        let mut p = Parser::default();
        p.push(text.as_bytes()).unwrap();
        p.finish().unwrap()
    }

    fn rotated() -> Refined {
        Refined {
            kind: Variant::Conventional,
            number: 1,
            tolerance: 0.001,
            cell: SolverCell {
                lattice: super::super::analysis::SolverLattice {
                    basis: [0., 4., 0., -5., 0., 0., 0., 0., 6.],
                },
                positions: vec![[0., 0.4, 0.], [0., 0., 0.], [0., 0., 0.375], [0.25, 0., 0.]],
                numbers: vec![3, 1, 4, 2],
            },
            linear: REF,
        }
    }
    const ROWS: &str = "a Fe2+ 0 0 0\nb Fe3+ 0.25 0 0\nc O2- 0 0.4 0\nd Li+ 0 0 0.375\n";

    fn run(h: &CellHistory, r: &Refined) -> Result<CopyReport, Error> {
        prepare(h, &serde_json::to_string(r).unwrap()).map(|s| serde_json::from_str(&s).unwrap())
    }
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-10, "{a} != {b}");
    }

    #[test]
    fn rotated_typed_copy_preserves_handedness_and_reopens() {
        let h = case(ROWS, false);
        let r = rotated();
        let out = run(&h, &r).unwrap();
        let reopened = parse(&out.cif);
        assert_eq!(reopened.declared_number, Some(1));
        assert_eq!(
            reopened
                .sites
                .iter()
                .map(|s| s.type_symbol.as_str())
                .collect::<Vec<_>>(),
            ["O2-", "Fe2+", "Li+", "Fe3+"]
        );
        assert_eq!(h.source().sites[1].type_symbol, "Fe3+");
        assert_eq!(h.source().sites[1].fractional, DVec3::new(0.25, 0., 0.));
        let delta = [3, 0, 2].map(|i| reopened.cartesian(reopened.sites[i].fractional));
        for (d, want) in delta.into_iter().zip([1., 2., 2.25]) {
            near(d.length(), want);
        }
        near(
            DMat3::from_cols(delta[0], delta[1], delta[2]).determinant(),
            4.5,
        );
        near(out.source_volume, 120.);
        near(out.derived_volume, 120.);
        near(out.volume_change_per_site_percent, 0.);
        let mut reflected = rotated();
        reflected.cell.lattice.basis[3] = 5.;
        assert!(run(&h, &reflected)
            .unwrap_err()
            .reason
            .contains("right-handed"));
    }

    #[test]
    fn refined_bcc_reduces_sites_without_claiming_lossless_geometry() {
        let h = case("a Fe 0 0 0\nb Fe 0.501 0.5 0.5\n", false);
        // Use an independently constructed body-centred primitive lattice,
        // written in a nonsingular right-handed basis. The source fixture
        // is orthorhombic; the physical x-separation differs from exact 1/2.
        let linear = [-0.5, 0.5, 0.5, 0.5, -0.5, 0.5, 0.5, 0.5, -0.5];
        let b = DMat3::from_cols_array(&[4., 0., 0., 0., 5., 0., 0., 0., 6.])
            * DMat3::from_cols_array(&linear);
        let r = Refined {
            kind: Variant::Primitive,
            number: 71,
            tolerance: 0.01,
            linear,
            cell: SolverCell {
                lattice: super::super::analysis::SolverLattice {
                    basis: b.to_cols_array(),
                },
                positions: vec![[0., 0., 0.]],
                numbers: vec![1],
            },
        };
        let out = run(&h, &r).unwrap();
        assert_eq!(out.derived_sites, 1);
        near(out.derived_volume, 60.);
        near(out.volume_change_per_site_percent, 0.);
        near((h.source().sites[1].fractional.x - 0.5) * 4., 0.004);
        assert!(out.cif.contains("Lattice and positions may differ"));
        assert_eq!(parse(&out.cif).sites[0].type_symbol, "Fe");
    }

    #[test]
    fn refuses_invalid_result_and_declared_bond_loss() {
        let h = case(ROWS, false);
        let mut r = rotated();
        r.cell.numbers[0] = 9;
        assert!(run(&h, &r)
            .unwrap_err()
            .reason
            .contains("unknown chemistry"));
        r.cell.numbers[0] = 1;
        assert!(run(&h, &r)
            .unwrap_err()
            .reason
            .contains("relative chemistry"));
        r.cell.numbers[0] = 3;
        r.linear[0] = 2.;
        assert!(run(&h, &r).unwrap_err().reason.contains("site count ratio"));
        r.linear[0] = 1.;
        r.cell.positions[0] = [1., 0., 0.];
        assert!(run(&h, &r).unwrap_err().reason.contains("coincident"));
        assert!(run(&case(ROWS, true), &rotated())
            .unwrap_err()
            .reason
            .contains("bond geometry"));
    }
}
