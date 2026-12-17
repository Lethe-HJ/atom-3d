//! Bounded, nonperiodic distance-based bond inference on Cartesian Å coordinates.
//!
//! Radii are Cordero et al. (2008), DOI 10.1039/B801115J. Use one
//! representative radius per element (single-bond estimate, independent of
//! coordination/spin). The 20% tolerance and 0.40 Å lower bound are viewer
//! heuristics, not rules for assigning bond order. Unsupported elements
//! (above Cm), nonfinite and out-of-range coordinates are not scored.

use crate::structure::Element;
use glam::DVec3;
use std::collections::HashMap;

const MIN_DISTANCE: f64 = 0.40;
const TOLERANCE: f64 = 1.20;
const MAX_ABS_COORDINATE: f64 = 1.0e12;
const NONE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug)]
pub struct BondAtom {
    pub point: DVec3,
    pub element: Element,
}

#[derive(Clone, Copy, Debug)]
pub struct BondLimits {
    pub max_atoms: usize,
    pub max_candidate_pairs: u32,
    pub max_bonds: usize,
}

impl Default for BondLimits {
    fn default() -> Self {
        Self {
            max_atoms: 24_576,
            max_candidate_pairs: 1_000_000,
            max_bonds: 24_576,
        }
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct BondResult {
    pub pairs: Vec<[u32; 2]>,
    pub candidate_pairs: u32,
    pub truncated: bool,
}

type Cell = [i64; 3];

enum Heads {
    Dense {
        lo: Cell,
        size: [usize; 3],
        heads: Vec<u32>,
    },
    Sparse(HashMap<Cell, u32>),
}
impl Heads {
    fn new(lo: Cell, hi: Cell, n: usize) -> Self {
        let size: [usize; 3] =
            std::array::from_fn(|i| usize::try_from(hi[i] - lo[i] + 1).unwrap_or(usize::MAX));
        let count = size.into_iter().try_fold(1usize, usize::checked_mul);
        if let Some(count) = count.filter(|&count| count <= n.saturating_mul(12).min(300_000)) {
            Self::Dense {
                lo,
                size,
                heads: vec![NONE; count],
            }
        } else {
            Self::Sparse(HashMap::with_capacity(n))
        }
    }

    fn dense_index(cell: Cell, lo: Cell, size: [usize; 3]) -> Option<usize> {
        let x = (cell[0] - lo[0]) as usize;
        let y = (cell[1] - lo[1]) as usize;
        let z = (cell[2] - lo[2]) as usize;
        if x >= size[0] || y >= size[1] || z >= size[2] {
            return None;
        }
        Some((z * size[1] + y) * size[0] + x)
    }

    fn get(&self, cell: Cell) -> u32 {
        match self {
            Self::Dense { lo, size, heads } => {
                Self::dense_index(cell, *lo, *size).map_or(NONE, |i| heads[i])
            }
            Self::Sparse(heads) => heads.get(&cell).copied().unwrap_or(NONE),
        }
    }

    fn insert(&mut self, cell: Cell, head: u32) -> u32 {
        match self {
            Self::Dense { lo, size, heads } => {
                let at = Self::dense_index(cell, *lo, *size).expect("indexed dense bounds");
                std::mem::replace(&mut heads[at], head)
            }
            Self::Sparse(heads) => heads.insert(cell, head).unwrap_or(NONE),
        }
    }
}

struct LinkedAtom {
    atom_index: u32,
    previous: u32,
    radius: f64,
}

/// Build a sparse linked-cell list in one pass; check only already inserted
/// atoms in adjacent cells so each unordered pair is checked at most once.
/// On budget exhaustion returns a deterministic prefix, marked truncated.
pub fn infer_bonds(atoms: &[BondAtom], limits: BondLimits) -> BondResult {
    let n = atoms.len().min(limits.max_atoms).min(u32::MAX as usize);
    let mut result = BondResult {
        truncated: n < atoms.len(),
        ..BondResult::default()
    };
    let atoms = &atoms[..n];
    if n < 2 {
        return result;
    }
    let radii: Vec<_> = atoms.iter().map(|a| radius(a.element)).collect();
    let max_radius = radii.iter().copied().fold(0.0, f64::max);
    if max_radius <= 0.0 {
        return result;
    }
    // Padding limits numerical error at supported coordinate magnitudes. Final
    // acceptance uses the exact pair cutoff, not this padded grid size.
    let width = 2.0 * max_radius * TOLERANCE + 0.001;
    let cell_of = |p: DVec3| p.to_array().map(|v| (v / width).floor() as i64);
    let valid = |point: DVec3, r: f64| {
        r > 0.0 && point.is_finite() && point.abs().max_element() <= MAX_ABS_COORDINATE
    };
    let mut lo = [i64::MAX; 3];
    let mut hi = [i64::MIN; 3];
    for (atom, &r) in atoms.iter().zip(&radii) {
        if valid(atom.point, r) {
            let c = cell_of(atom.point);
            for i in 0..3 {
                lo[i] = lo[i].min(c[i]);
                hi[i] = hi[i].max(c[i]);
            }
        }
    }
    if lo[0] == i64::MAX {
        return result;
    }
    let mut heads = Heads::new(lo, hi, n);
    let mut linked: Vec<LinkedAtom> = Vec::with_capacity(n);

    for (i, (&atom, r)) in atoms.iter().zip(radii).enumerate() {
        if !valid(atom.point, r) {
            continue;
        }
        let here = cell_of(atom.point);
        let reach = DVec3::splat(TOLERANCE * (r + max_radius) + 0.001);
        let lo = cell_of(atom.point - reach);
        let hi = cell_of(atom.point + reach);
        for x in lo[0].max(here[0] - 1)..=hi[0].min(here[0] + 1) {
            for y in lo[1].max(here[1] - 1)..=hi[1].min(here[1] + 1) {
                for z in lo[2].max(here[2] - 1)..=hi[2].min(here[2] + 1) {
                    let mut index = heads.get([x, y, z]);
                    while index != NONE {
                        if result.candidate_pairs == limits.max_candidate_pairs {
                            result.truncated = true;
                            return result;
                        }
                        result.candidate_pairs += 1;
                        let previous = &linked[index as usize];
                        let d2 = atom
                            .point
                            .distance_squared(atoms[previous.atom_index as usize].point);
                        let cutoff = TOLERANCE * (r + previous.radius);
                        if d2 >= MIN_DISTANCE * MIN_DISTANCE && d2 <= cutoff * cutoff {
                            if result.pairs.len() == limits.max_bonds {
                                result.truncated = true;
                                return result;
                            }
                            result.pairs.push([previous.atom_index, i as u32]);
                        }
                        index = previous.previous;
                    }
                }
            }
        }
        let previous = heads.insert(here, linked.len() as u32);
        linked.push(LinkedAtom {
            atom_index: i as u32,
            previous,
            radius: r,
        });
    }
    result
}

// Values in Å (the representative C, Mn, Fe and Co values use the common
// C-order and low-spin transition-metal defaults). Noble-gas radii, where
// tabulated, supply geometry only; no valence or electronic model is applied.
fn radius(element: Element) -> f64 {
    match element.symbol() {
        "H" => 0.31,
        "He" => 0.28,
        "Li" => 1.28,
        "Be" => 0.96,
        "B" => 0.84,
        "C" => 0.76,
        "N" => 0.71,
        "O" => 0.66,
        "F" => 0.57,
        "Ne" => 0.58,
        "Na" => 1.66,
        "Mg" => 1.41,
        "Al" => 1.21,
        "Si" => 1.11,
        "P" => 1.07,
        "S" => 1.05,
        "Cl" => 1.02,
        "Ar" => 1.06,
        "K" => 2.03,
        "Ca" => 1.76,
        "Sc" => 1.70,
        "Ti" => 1.60,
        "V" => 1.53,
        "Cr" => 1.39,
        "Mn" => 1.39,
        "Fe" => 1.32,
        "Co" => 1.26,
        "Ni" => 1.24,
        "Cu" => 1.32,
        "Zn" => 1.22,
        "Ga" => 1.22,
        "Ge" => 1.20,
        "As" => 1.19,
        "Se" => 1.20,
        "Br" => 1.20,
        "Kr" => 1.16,
        "Rb" => 2.20,
        "Sr" => 1.95,
        "Y" => 1.90,
        "Zr" => 1.75,
        "Nb" => 1.64,
        "Mo" => 1.54,
        "Tc" => 1.47,
        "Ru" => 1.46,
        "Rh" => 1.42,
        "Pd" => 1.39,
        "Ag" => 1.45,
        "Cd" => 1.44,
        "In" => 1.42,
        "Sn" => 1.39,
        "Sb" => 1.39,
        "Te" => 1.38,
        "I" => 1.39,
        "Xe" => 1.40,
        "Cs" => 2.44,
        "Ba" => 2.15,
        "La" => 2.07,
        "Ce" => 2.04,
        "Pr" => 2.03,
        "Nd" => 2.01,
        "Pm" => 1.99,
        "Sm" => 1.98,
        "Eu" => 1.98,
        "Gd" => 1.96,
        "Tb" => 1.94,
        "Dy" => 1.92,
        "Ho" => 1.92,
        "Er" => 1.89,
        "Tm" => 1.90,
        "Yb" => 1.87,
        "Lu" => 1.87,
        "Hf" => 1.75,
        "Ta" => 1.70,
        "W" => 1.62,
        "Re" => 1.51,
        "Os" => 1.44,
        "Ir" => 1.41,
        "Pt" => 1.36,
        "Au" => 1.36,
        "Hg" => 1.32,
        "Tl" => 1.45,
        "Pb" => 1.46,
        "Bi" => 1.48,
        "Po" => 1.40,
        "At" => 1.50,
        "Rn" => 1.50,
        "Fr" => 2.60,
        "Ra" => 2.21,
        "Ac" => 2.15,
        "Th" => 2.06,
        "Pa" => 2.00,
        "U" => 1.96,
        "Np" => 1.90,
        "Pu" => 1.87,
        "Am" => 1.80,
        "Cm" => 1.69,
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(symbol: &str, x: f64, y: f64, z: f64) -> BondAtom {
        BondAtom {
            point: DVec3::new(x, y, z),
            element: Element::parse(symbol).unwrap(),
        }
    }

    #[test]
    fn water_crosses_cell_planes_no_false_hydrogen_bond_or_duplicate() {
        let atoms = [
            atom("O", -0.2, 0.0, 0.0),
            atom("H", 0.7572, 0.0, 0.0),
            atom("H", -0.440, 0.927, 0.0),
            atom("O", -0.2, 0.0, 0.0),
        ];
        let mut r = infer_bonds(&atoms, BondLimits::default());
        r.pairs.sort_unstable();
        assert_eq!(r.pairs, [[0, 1], [0, 2], [1, 3], [2, 3]]);
        assert!(!r.truncated);
    }

    #[test]
    fn inferred_pairs_match_brute_force_in_a_translated_mixed_cloud() {
        let mut seed = 0x73104a_u32;
        let mut coord = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (f64::from(seed) / f64::from(u32::MAX) - 0.5) * 24.0
        };
        for delta in [0.0, -13.731, 999_999_900_000.0] {
            let atoms: Vec<_> = (0..480)
                .map(|i| {
                    atom(
                        ["H", "C", "O", "Fe", "Cs"][i % 5],
                        coord() + delta,
                        coord() - delta,
                        coord(),
                    )
                })
                .collect();
            let mut reference = Vec::new();
            for (i, a) in atoms.iter().enumerate() {
                for (j, b) in atoms.iter().enumerate().skip(i + 1) {
                    let edge = TOLERANCE * (radius(a.element) + radius(b.element));
                    if (MIN_DISTANCE * MIN_DISTANCE..=edge * edge)
                        .contains(&a.point.distance_squared(b.point))
                    {
                        reference.push([i as u32, j as u32]);
                    }
                }
            }
            let mut actual = infer_bonds(&atoms, BondLimits::default());
            actual.pairs.sort_unstable();
            assert_eq!(actual.pairs, reference);
            assert!(!actual.truncated);
        }
    }

    #[test]
    fn full_viewport_chain_returns_all_bonds_with_linear_candidate_count() {
        let atoms: Vec<_> = (0..24_576)
            .map(|i| atom("C", f64::from(i) * 1.54, 0.0, 0.0))
            .collect();
        let start = std::time::Instant::now();
        let result = infer_bonds(&atoms, BondLimits::default());
        eprintln!(
            "bond-view sample: {} atoms, {} candidate checks, {} edges, {:?}",
            atoms.len(),
            result.candidate_pairs,
            result.pairs.len(),
            start.elapsed()
        );
        assert_eq!(result.pairs.len(), atoms.len() - 1);
        assert!(result.candidate_pairs < 4 * atoms.len() as u32);
        assert!(!result.truncated);
    }

    #[test]
    fn sparse_cloud_does_not_test_all_pairs_and_dense_budgets_are_enforced() {
        let sparse: Vec<_> = (0..10_000)
            .map(|i| atom("C", f64::from(i) * 10.0, 0.0, 0.0))
            .collect();
        assert_eq!(
            infer_bonds(&sparse, BondLimits::default()).candidate_pairs,
            0
        );
        let dense = vec![atom("C", 0.0, 0.0, 0.0); 1000];
        let capped = infer_bonds(
            &dense,
            BondLimits {
                max_candidate_pairs: 137,
                ..BondLimits::default()
            },
        );
        assert_eq!(capped.candidate_pairs, 137);
        assert_eq!(capped.pairs.len(), 0);
        assert!(capped.truncated);

        let three = [
            atom("C", 0.0, 0.0, 0.0),
            atom("C", 1.0, 0.0, 0.0),
            atom("C", 0.0, 1.0, 0.0),
        ];
        let capped = infer_bonds(
            &three,
            BondLimits {
                max_bonds: 1,
                ..BondLimits::default()
            },
        );
        assert_eq!(capped.pairs.len(), 1);
        assert!(capped.truncated);
        let atom_cap = infer_bonds(
            &three,
            BondLimits {
                max_atoms: 2,
                ..BondLimits::default()
            },
        );
        assert_eq!(atom_cap.pairs, [[0, 1]]);
        assert!(atom_cap.truncated);
    }
}
