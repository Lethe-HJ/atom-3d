//! Bounded, nonperiodic distance-based bond inference on Cartesian Å coordinates.
//!
//! Radii are Cordero et al. (2008), DOI 10.1039/B801115J. Use one
//! representative radius per element (single-bond estimate, independent of
//! coordination/spin). The 20% tolerance and 0.40 Å lower bound are viewer
//! heuristics, not rules for assigning bond order. Unsupported elements
//! (above Cm), nonfinite and out-of-range coordinates are not scored.
//!
//! Molecular mode greedily filters proximity candidates by allowed neighbor
//! count, with shorter normalized distances first. This is inspired by
//! [Open Babel ConnectTheDots](https://openbabel.org/api/3.0/classOpenBabel_1_1OBMol.shtml)
//! and [RDKit's valence rules](https://www.rdkit.org/docs/RDKit_Book.html#valence-calculation-and-allowed-valences),
//! not a reimplementation: RDKit counts summed bond orders and implicit H,
//! while this viewer counts only explicitly drawn neighbors. This routine
//! does not resolve bond order, radicals, aromaticity, or formal charge.

use crate::structure::Element;
use glam::DVec3;
use std::{
    cmp::Ordering,
    collections::{BinaryHeap, HashMap},
};

pub(crate) const MIN_DISTANCE: f64 = 0.40;
pub(crate) const TOLERANCE: f64 = 1.20;
const MAX_ABS_COORDINATE: f64 = 1.0e12;
const NONE: u32 = u32::MAX;
// At 16 bytes per ranked edge this bounds the molecular candidate heap to
// about 4 MiB independently of the dense-pair scan budget.
const MAX_RANKED_CONTACTS: usize = 262_144;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BondMode {
    /// Best normalized-distance contacts first; bound neighbor counts by
    /// common molecular element/formal-charge states.
    Molecular,
    /// Geometry contacts only; keep legitimate higher coordination.
    Coordination,
}

#[derive(Clone, Copy)]
struct Contact {
    normalized_d2: f64,
    pair: [u32; 2],
}

impl Ord for Contact {
    fn cmp(&self, other: &Self) -> Ordering {
        self.normalized_d2
            .total_cmp(&other.normalized_d2)
            .then_with(|| self.pair.cmp(&other.pair))
    }
}
impl PartialOrd for Contact {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Contact {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Contact {}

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
        let x = usize::try_from(cell[0] - lo[0]).ok()?;
        let y = usize::try_from(cell[1] - lo[1]).ok()?;
        let z = usize::try_from(cell[2] - lo[2]).ok()?;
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

/// Backwards-compatible, geometry-only inference.
pub fn infer_bonds(atoms: &[BondAtom], limits: BondLimits) -> BondResult {
    infer_bonds_with_mode(atoms, limits, BondMode::Coordination)
}

/// Like [`infer_bonds_with_charges`], using neutral molecular assumptions.
pub fn infer_bonds_with_mode(atoms: &[BondAtom], limits: BondLimits, mode: BondMode) -> BondResult {
    infer_bonds_with_charges(atoms, None, limits, mode)
}

/// Build a linked-cell list and score each nearby unordered pair at most
/// once. Molecular mode retains the best bounded subset of distance candidates
/// and filters against both atoms' neighbor ceilings. Coordination mode
/// ignores formal charges and returns geometric contacts in traversal order.
/// Charges, when supplied in molecular mode, must have one entry per atom.
/// Invalid charge array length returns an empty truncated result.
pub fn infer_bonds_with_charges(
    atoms: &[BondAtom],
    charges: Option<&[i8]>,
    limits: BondLimits,
    mode: BondMode,
) -> BondResult {
    infer_contacts(atoms, charges, None, limits, mode)
}

/// Crystal contact visualization with optional explicitly supplied oxidation
/// signs. For the marked ionic geometry, keep opposite sign and unknown/neutral
/// pairs, but reject known equal nonzero signs. This is a display heuristic,
/// not a general exclusion of same-sign interactions or proof of a bond.
/// Only pass these values for structures with a meaningful ionic model.
pub fn infer_crystal_bonds(
    atoms: &[BondAtom],
    oxidation_signs: Option<&[i8]>,
    limits: BondLimits,
) -> BondResult {
    infer_contacts(atoms, None, oxidation_signs, limits, BondMode::Coordination)
}

fn infer_contacts(
    atoms: &[BondAtom],
    charges: Option<&[i8]>,
    oxidation_signs: Option<&[i8]>,
    limits: BondLimits,
    mode: BondMode,
) -> BondResult {
    // Coordination display is often sampled from a much larger structure.
    // In that case, amortize cell lookups over every atom in an occupied cell.
    // Keep the row-ordered scan for smaller sets and molecular rankings.
    let cell_pairs = mode == BondMode::Coordination && atoms.len().min(limits.max_atoms) >= 4_096;
    infer_contacts_scan(atoms, charges, oxidation_signs, limits, mode, cell_pairs)
}

fn infer_contacts_scan(
    atoms: &[BondAtom],
    charges: Option<&[i8]>,
    oxidation_signs: Option<&[i8]>,
    limits: BondLimits,
    mode: BondMode,
    cell_pairs: bool,
) -> BondResult {
    let molecular = mode == BondMode::Molecular;
    if (molecular && charges.is_some_and(|values| values.len() != atoms.len()))
        || oxidation_signs.is_some_and(|values| values.len() != atoms.len())
    {
        return BondResult {
            truncated: true,
            ..BondResult::default()
        };
    }
    let n = atoms.len().min(limits.max_atoms).min(u32::MAX as usize);
    let mut result = BondResult {
        truncated: n < atoms.len(),
        ..BondResult::default()
    };
    let atoms = &atoms[..n];
    if n < 2 {
        return result;
    }
    let mut ceilings = if molecular {
        atoms
            .iter()
            .enumerate()
            .map(|(i, a)| max_neighbors(a.element, charges.map_or(0, |values| values[i])))
            .collect()
    } else {
        Vec::new()
    };
    let radii: Vec<_> = atoms
        .iter()
        .enumerate()
        .map(|(i, a)| {
            if molecular && ceilings[i] == 0 {
                0.0
            } else {
                radius(a.element)
            }
        })
        .collect();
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
    let heads = Heads::new(lo, hi, n);
    let ranked_limit = MAX_RANKED_CONTACTS.min(limits.max_candidate_pairs as usize);
    let mut ranked = BinaryHeap::new();
    let mut visit = |i: u32, j: u32, radius_sum: f64| {
        if result.candidate_pairs == limits.max_candidate_pairs {
            result.truncated = true;
            return false;
        }
        result.candidate_pairs += 1;
        if let Some(signs) = oxidation_signs {
            let a = signs[i as usize].signum();
            let b = signs[j as usize].signum();
            if a != 0 && a == b {
                return true;
            }
        }
        let d2 = atoms[i as usize]
            .point
            .distance_squared(atoms[j as usize].point);
        let cutoff = TOLERANCE * radius_sum;
        if d2 >= MIN_DISTANCE * MIN_DISTANCE && d2 <= cutoff * cutoff {
            let pair = [i.min(j), i.max(j)];
            if molecular {
                let candidate = Contact {
                    normalized_d2: d2 / (radius_sum * radius_sum),
                    pair,
                };
                if ranked.len() < ranked_limit {
                    ranked.push(candidate);
                } else {
                    result.truncated = true;
                    if let Some(mut weakest) = ranked.peek_mut() {
                        if candidate < *weakest {
                            *weakest = candidate;
                        }
                    }
                }
            } else {
                if result.pairs.len() == limits.max_bonds {
                    result.truncated = true;
                    return false;
                }
                result.pairs.push(pair);
            }
        }
        true
    };
    if cell_pairs {
        scan_cell_pairs(atoms, &radii, heads, cell_of, valid, &mut visit);
    } else {
        scan_by_atom(atoms, &radii, max_radius, heads, cell_of, valid, &mut visit);
    }

    if molecular {
        for contact in ranked.into_sorted_vec() {
            let [a, b] = contact.pair.map(|index| index as usize);
            if ceilings[a] == 0 || ceilings[b] == 0 {
                continue;
            }
            if result.pairs.len() == limits.max_bonds {
                result.truncated = true;
                break;
            }
            ceilings[a] -= 1;
            ceilings[b] -= 1;
            result.pairs.push(contact.pair);
        }
    }
    result
}

/// Legacy row-ordered scan, especially cheap for small jobs.
fn scan_by_atom(
    atoms: &[BondAtom],
    radii: &[f64],
    max_radius: f64,
    mut heads: Heads,
    cell_of: impl Fn(DVec3) -> Cell,
    valid: impl Fn(DVec3, f64) -> bool,
    visit: &mut impl FnMut(u32, u32, f64) -> bool,
) {
    let mut linked: Vec<LinkedAtom> = Vec::with_capacity(atoms.len());
    for (i, (&atom, &r)) in atoms.iter().zip(radii).enumerate() {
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
                        let previous = &linked[index as usize];
                        index = previous.previous;
                        if !visit(previous.atom_index, i as u32, r + previous.radius) {
                            return;
                        }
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
}

struct OccupiedCell {
    key: Cell,
    lo: DVec3,
    hi: DVec3,
    max_radius: f64,
    head: u32,
}

const FORWARD_NEIGHBORS: [[i64; 3]; 13] = [
    [0, 0, 1],
    [0, 1, -1],
    [0, 1, 0],
    [0, 1, 1],
    [1, -1, -1],
    [1, -1, 0],
    [1, -1, 1],
    [1, 0, -1],
    [1, 0, 0],
    [1, 0, 1],
    [1, 1, -1],
    [1, 1, 0],
    [1, 1, 1],
];

/// Index occupied cells once, then visit each occupied cell and its 13
/// forward neighbors. Tight per-cell bounds reject separated cells without
/// checking atom pairs. Traversal has no dependency on map iteration order.
fn scan_cell_pairs(
    atoms: &[BondAtom],
    radii: &[f64],
    mut heads: Heads,
    cell_of: impl Fn(DVec3) -> Cell,
    valid: impl Fn(DVec3, f64) -> bool,
    visit: &mut impl FnMut(u32, u32, f64) -> bool,
) {
    let mut cells: Vec<OccupiedCell> = Vec::new();
    let mut linked: Vec<LinkedAtom> = Vec::with_capacity(atoms.len());
    for (i, (&atom, &r)) in atoms.iter().zip(radii).enumerate() {
        if !valid(atom.point, r) {
            continue;
        }
        let key = cell_of(atom.point);
        let entry = heads.get(key);
        let entry = if entry == NONE {
            let id = cells.len();
            heads.insert(key, id as u32);
            cells.push(OccupiedCell {
                key,
                lo: atom.point,
                hi: atom.point,
                max_radius: r,
                head: NONE,
            });
            id
        } else {
            let id = entry as usize;
            let cell = &mut cells[id];
            cell.lo = cell.lo.min(atom.point);
            cell.hi = cell.hi.max(atom.point);
            cell.max_radius = cell.max_radius.max(r);
            id
        };
        let previous = std::mem::replace(&mut cells[entry].head, linked.len() as u32);
        linked.push(LinkedAtom {
            atom_index: i as u32,
            previous,
            radius: r,
        });
    }

    for cell in &cells {
        // Within this cell, compare each atom only to atoms preceding it.
        let mut a = cell.head;
        while a != NONE {
            let first = &linked[a as usize];
            a = first.previous;
            let mut b = a;
            while b != NONE {
                let second = &linked[b as usize];
                b = second.previous;
                if !visit(
                    first.atom_index,
                    second.atom_index,
                    first.radius + second.radius,
                ) {
                    return;
                }
            }
        }

        for [x, y, z] in FORWARD_NEIGHBORS {
            let [i, j, k] = cell.key;
            let id = heads.get([i + x, j + y, k + z]);
            if id == NONE {
                continue;
            }
            let other = &cells[id as usize];
            let gap = (other.lo - cell.hi)
                .max(cell.lo - other.hi)
                .max(DVec3::ZERO);
            let reach = TOLERANCE * (cell.max_radius + other.max_radius);
            if gap.length_squared() > reach * reach {
                continue;
            }
            let mut a = cell.head;
            while a != NONE {
                let first = &linked[a as usize];
                a = first.previous;
                // Across cells, prune each atom against the neighbor AABB.
                // This matters with mixed radii or a sampled structure with
                // disconnected surface patches in the same spatial bin.
                let point = atoms[first.atom_index as usize].point;
                let gap = (other.lo - point).max(point - other.hi).max(DVec3::ZERO);
                let reach = TOLERANCE * (first.radius + other.max_radius);
                if gap.length_squared() > reach * reach {
                    continue;
                }
                let mut b = other.head;
                while b != NONE {
                    let second = &linked[b as usize];
                    b = second.previous;
                    if !visit(
                        first.atom_index,
                        second.atom_index,
                        first.radius + second.radius,
                    ) {
                        return;
                    }
                }
            }
        }
    }
}

// Common states only. Cap each neighbor as one because the viewer has no
// assigned bond order. Treat all neutral halogens conservatively as terminal;
// many hypervalent interhalogens/oxohalogen states need an external graph.
// Unknown charged environments, metals, noble gases and ionic metal contacts
// are intentionally left unbonded here; use geometry-only Coordination mode
// to view contacts, or explicit bond topology for chemical interpretation.
fn max_neighbors(element: Element, charge: i8) -> u8 {
    match (element.symbol(), charge) {
        ("H" | "F" | "Cl" | "Br" | "I" | "At", 0) => 1,
        ("B" | "N", 0) => 3,
        ("C" | "Si" | "Ge", 0) => 4,
        ("O", 0) => 2,
        ("P" | "As", 0) => 5,
        ("S" | "Se" | "Te", 0) => 6,
        ("B", -1) | ("N", 1) | ("P", 1) => 4,
        ("B", 1) | ("N", -1) => 2,
        ("C" | "Si", -1 | 1) | ("O", 1) => 3,
        ("O", -1) => 1,
        // Common hexafluorophosphate and protonated sulfur states.
        ("P", -1) => 6,
        ("S", 1) => 3,
        _ => 0,
    }
}

// Values in Å (the representative C, Mn, Fe and Co values use the common
// C-order and low-spin transition-metal defaults). Noble-gas radii, where
// tabulated, supply geometry only; no valence or electronic model is applied.
pub(crate) fn radius(element: Element) -> f64 {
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
    fn molecular_carbon_chooses_four_best_contacts_not_the_first_four() {
        let atoms = [
            atom("C", 0.0, 0.0, 0.0),
            atom("H", 1.22, 0.0, 0.0), // weak, deliberately first
            atom("H", -1.07, 0.0, 0.0),
            atom("H", 0.0, 1.00, 0.0),
            atom("H", 0.0, -1.04, 0.0),
            atom("H", 0.0, 0.0, 1.02),
        ];
        let limits = BondLimits::default();
        let result = infer_bonds_with_mode(&atoms, limits, BondMode::Molecular);
        assert_eq!(result.pairs, [[0, 3], [0, 5], [0, 4], [0, 2]]);
        assert!(!result.truncated);
        assert_eq!(
            infer_bonds_with_mode(&atoms, limits, BondMode::Coordination)
                .pairs
                .len(),
            5
        );
        assert_eq!(
            infer_bonds(&atoms, limits),
            infer_bonds_with_mode(&atoms, limits, BondMode::Coordination)
        );
    }

    #[test]
    fn molecular_terminal_hydrogen_gets_at_most_one_neighbor() {
        let atoms = [
            atom("H", 0.0, 0.0, 0.0),
            atom("C", -1.11, 0.0, 0.0),
            atom("C", 1.03, 0.0, 0.0),
        ];
        let result = infer_bonds_with_mode(&atoms, BondLimits::default(), BondMode::Molecular);
        assert_eq!(result.pairs, [[0, 2]]);
    }

    #[test]
    fn molecular_formal_charge_allows_ammonium_and_caps_oxygen() {
        let d = 1.02 / 3.0_f64.sqrt();
        let atoms = [
            atom("N", 0.0, 0.0, 0.0),
            atom("H", d, d, d),
            atom("H", d, -d, -d),
            atom("H", -d, d, -d),
            atom("H", -d, -d, d),
        ];
        let limits = BondLimits::default();
        assert_eq!(
            infer_bonds_with_mode(&atoms, limits, BondMode::Molecular)
                .pairs
                .len(),
            3
        );
        assert_eq!(
            infer_bonds_with_charges(&atoms, Some(&[1, 0, 0, 0, 0]), limits, BondMode::Molecular)
                .pairs
                .len(),
            4
        );
        assert!(
            infer_bonds_with_charges(&atoms, Some(&[1]), limits, BondMode::Molecular).truncated
        );
        let oxygen = [
            atom("O", 0.0, 0.0, 0.0),
            atom("H", -1.0, 0.0, 0.0),
            atom("H", 1.0, 0.0, 0.0),
        ];
        let result =
            infer_bonds_with_charges(&oxygen, Some(&[-1, 0, 0]), limits, BondMode::Molecular);
        assert_eq!(result.pairs, [[0, 1]]);
    }

    #[test]
    fn molecular_allows_pf5_sf6_while_coordination_retains_fivefold_metal() {
        let limits = BondLimits::default();
        for (symbol, count) in [("P", 5), ("S", 6), ("Fe", 5)] {
            let mut atoms = vec![atom(symbol, 0.0, 0.0, 0.0)];
            for (x, y, z) in [
                (1.60, 0.0, 0.0),
                (-1.60, 0.0, 0.0),
                (0.0, 1.60, 0.0),
                (0.0, -1.60, 0.0),
                (0.0, 0.0, 1.60),
                (0.0, 0.0, -1.60),
            ]
            .into_iter()
            .take(count)
            {
                atoms.push(atom("F", x, y, z));
            }
            let m = infer_bonds_with_mode(&atoms, limits, BondMode::Molecular);
            assert_eq!(m.pairs.len(), if symbol == "Fe" { 0 } else { count });
            let c = infer_bonds_with_mode(&atoms, limits, BondMode::Coordination);
            assert_eq!(c.pairs.len(), count);
            assert!(!c.truncated && !m.truncated);
        }
    }

    #[test]
    fn molecular_deterministic_priority_and_bounded_scan_agree_with_brute_force() {
        let mut state = 5_u32;
        let mut rand = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(state) / f64::from(u32::MAX) * 9.0
        };
        let atoms: Vec<_> = (0..300)
            .map(|i| {
                atom(
                    ["C", "H", "O", "S", "N", "Fe"][i % 6],
                    rand(),
                    rand(),
                    rand(),
                )
            })
            .collect();
        let mut ceilings: Vec<_> = atoms.iter().map(|a| max_neighbors(a.element, 0)).collect();
        let mut contacts = Vec::new();
        for (i, a) in atoms.iter().enumerate() {
            for (j, b) in atoms.iter().enumerate().skip(i + 1) {
                if ceilings[i] == 0 || ceilings[j] == 0 {
                    continue;
                }
                let radii = radius(a.element) + radius(b.element);
                let d2 = a.point.distance_squared(b.point);
                let cutoff = TOLERANCE * radii;
                if (MIN_DISTANCE * MIN_DISTANCE..=cutoff * cutoff).contains(&d2) {
                    contacts.push(Contact {
                        normalized_d2: d2 / (radii * radii),
                        pair: [i as u32, j as u32],
                    });
                }
            }
        }
        contacts.sort_unstable();
        let expected: Vec<_> = contacts
            .into_iter()
            .filter_map(|c| {
                let [a, b] = c.pair.map(|v| v as usize);
                if ceilings[a] == 0 || ceilings[b] == 0 {
                    return None;
                }
                ceilings[a] -= 1;
                ceilings[b] -= 1;
                Some(c.pair)
            })
            .collect();
        let limits = BondLimits::default();
        let result = infer_bonds_with_mode(&atoms, limits, BondMode::Molecular);
        assert_eq!(result.pairs, expected);
        assert!(!result.truncated);
        for limits in [
            BondLimits {
                max_candidate_pairs: 71,
                ..limits
            },
            BondLimits {
                max_bonds: 2,
                ..limits
            },
        ] {
            let result = infer_bonds_with_mode(&atoms, limits, BondMode::Molecular);
            assert_eq!(
                result,
                infer_bonds_with_mode(&atoms, limits, BondMode::Molecular)
            );
            assert!(result.truncated);
            assert!(result.pairs.len() <= limits.max_bonds);
            assert!(result.candidate_pairs <= limits.max_candidate_pairs);
        }
    }

    #[test]
    fn crystal_filters_known_equal_oxidation_signs_without_guessing_unknowns() {
        let atoms = [
            atom("Li", 0.0, 0.0, 0.0),
            atom("Fe", 1.6, 0.0, 0.0),
            atom("O", 0.0, 1.6, 0.0),
            atom("P", 0.0, 0.0, 1.6),
        ];
        let limits = BondLimits::default();
        let signs = [1, 2, -2, 0];
        let mut known = infer_crystal_bonds(&atoms, Some(&signs), limits);
        known.pairs.sort_unstable();
        assert!(!known.pairs.contains(&[0, 1])); // Li/Fe same nonzero sign
        assert!(known.pairs.contains(&[0, 2])); // Li/O opposite signs
        assert!(known.pairs.contains(&[1, 2])); // Fe/O opposite signs
        assert!(known.pairs.contains(&[0, 3])); // P sign unknown
        let geometry = infer_bonds(&atoms, limits);
        assert!(geometry.pairs.contains(&[0, 1]));
        assert_eq!(geometry, infer_crystal_bonds(&atoms, None, limits));
        assert_eq!(known.candidate_pairs, geometry.candidate_pairs);
        assert!(infer_crystal_bonds(&atoms, Some(&[]), limits).truncated);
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
    fn occupied_cell_scan_matches_row_scan_with_ionic_flags_and_limits() {
        let mut seed = 0x2a94b0_u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(seed) / f64::from(u32::MAX)
        };
        let atoms: Vec<_> = (0..8192)
            .map(|i| {
                atom(
                    ["P", "Fe", "O", "Cs"][i % 4],
                    9.9e11 + rnd() * 180.0,
                    rnd() * 180.0,
                    rnd() * 180.0,
                )
            })
            .collect();
        let ionic: Vec<_> = (0..atoms.len()).map(|i| [5, 2, -2, 0][i % 4]).collect();
        let limits = BondLimits {
            max_bonds: 500_000,
            ..BondLimits::default()
        };
        let infer = |limits, cell_pairs| {
            infer_contacts_scan(
                &atoms,
                None,
                Some(&ionic),
                limits,
                BondMode::Coordination,
                cell_pairs,
            )
        };
        let mut baseline = infer(limits, false);
        let mut cells = infer(limits, true);
        baseline.pairs.sort_unstable();
        cells.pairs.sort_unstable();
        assert_eq!(baseline.pairs, cells.pairs);
        assert!(!baseline.truncated && !cells.truncated);
        assert!(cells.pairs.windows(2).all(|edges| edges[0] != edges[1]));
        for limits in [
            BondLimits {
                max_candidate_pairs: 174,
                ..limits
            },
            BondLimits {
                max_bonds: 10,
                ..limits
            },
        ] {
            let result = infer(limits, true);
            assert!(result.truncated);
            assert!(result.candidate_pairs <= limits.max_candidate_pairs);
            assert!(result.pairs.len() <= limits.max_bonds);
        }
    }

    #[test]
    #[ignore = "explicit native release-mode comparison for engineering notes"]
    fn occupied_cell_performance_comparison() {
        use std::{hint::black_box, time::Instant};
        let fcc = |step: f64, stride: usize| {
            let mut sites = Vec::new();
            for i in 0..96_u32 {
                for j in 0..96_u32 {
                    for k in 0..96_u32 {
                        if (i + j + k) % 2 > 0 {
                            continue;
                        }
                        sites.push(atom(
                            "Au",
                            f64::from(i) * step,
                            f64::from(j) * step,
                            f64::from(k) * step,
                        ));
                    }
                }
            }
            // Interleave chunks to approximate nonspatial LOD sampling order.
            sites
                .into_iter()
                .step_by(stride)
                .take(24_576)
                .collect::<Vec<_>>()
        };
        let sparse: Vec<_> = (0..24_576)
            .map(|i| {
                atom(
                    "C",
                    f64::from(i % 37) * 12.0,
                    f64::from((i / 37) % 37) * 12.0,
                    f64::from(i / 1369) * 12.0,
                )
            })
            .collect();
        let chain: Vec<_> = (0..24_576)
            .map(|i| atom("C", f64::from(i) * 1.54, 0.0, 0.0))
            .collect();
        for (name, atoms) in [
            ("sparse", sparse),
            ("fcc", fcc(2.04, 1)),
            ("fcc-lod", fcc(2.04, 17)),
            ("chain", chain),
        ] {
            let limits = BondLimits {
                max_bonds: 500_000,
                max_candidate_pairs: 5_000_000,
                ..BondLimits::default()
            };
            let run = |cells| {
                infer_contacts_scan(&atoms, None, None, limits, BondMode::Coordination, cells)
            };
            let mut base = run(false);
            let mut opt = run(true);
            eprintln!(
                "{name}: {} atoms, checks {} → {}, edges {}",
                atoms.len(),
                base.candidate_pairs,
                opt.candidate_pairs,
                base.pairs.len()
            );
            base.pairs.sort_unstable();
            opt.pairs.sort_unstable();
            assert_eq!(base.pairs, opt.pairs);
            assert!(!base.truncated && !opt.truncated);
            let mut times = [Vec::new(), Vec::new()];
            for i in 0..24 {
                for j in 0..2 {
                    let index = (i + j) % 2;
                    let start = Instant::now();
                    black_box(run(index != 0));
                    times[index].push(start.elapsed());
                }
            }
            for t in &mut times {
                t.sort_unstable();
            }
            eprintln!(
                "{name}: median row vs cell = {:?} → {:?}",
                times[0][12], times[1][12]
            );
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
