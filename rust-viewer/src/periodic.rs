//! Compact periodic images: one source structure, integer lattice offsets, no copied atoms.
use crate::structure::{Element, Structure};
use glam::DVec3;
use std::fmt;

#[cfg(target_arch = "wasm32")]
pub(crate) const MAX_PERIODIC_ATOMS: u64 = 20_000_000;

const MIN_RELATIVE_VOLUME: f64 = 1.0e-12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeriodicError {
    MissingCell,
    MismatchedSource,
    InvalidCell,
    EmptySource,
    ZeroRepetition,
    CountOverflow,
    AtomLimit { requested: u64, limit: u64 },
    TranslationOverflow,
}

impl fmt::Display for PeriodicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::MismatchedSource => f.write_str("edited geometry belongs to a different source"),
            Self::MissingCell => f.write_str("source structure has no periodic cell"),
            Self::InvalidCell => f.write_str("lattice basis must be finite and nondegenerate"),
            Self::EmptySource => f.write_str("source structure has no atoms"),
            Self::ZeroRepetition => f.write_str("each lattice repetition must be positive"),
            Self::CountOverflow => f.write_str("periodic instance count overflowed u64"),
            Self::AtomLimit { requested, limit } => {
                write!(f, "{requested} periodic atoms exceed the limit of {limit}")
            }
            Self::TranslationOverflow => f.write_str("periodic translation is not finite"),
        }
    }
}

impl std::error::Error for PeriodicError {}

/// Triclinic cell in Å. `basis[0..3]` are the Cartesian **columns** a, b, c:
/// a fractional coordinate (u,v,w) maps to u·a + v·b + w·c.
#[derive(Debug, Clone, Copy)]
pub struct PeriodicCell {
    basis: [DVec3; 3],
    scale: [f64; 3],
    dual_scaled: [DVec3; 3],
}

impl PeriodicCell {
    pub fn new(basis: [DVec3; 3]) -> Result<Self, PeriodicError> {
        if !basis.iter().all(|col| col.is_finite()) {
            return Err(PeriodicError::InvalidCell);
        }
        let scale = basis.map(|col| col.abs().max_element());
        if scale.contains(&0.0) {
            return Err(PeriodicError::InvalidCell);
        }
        // Validate a dimensionless triple product so changing Å scale does not
        // alter the degeneracy test or overflow the determinant.
        let [a, b, c] = std::array::from_fn(|i| divide(basis[i], scale[i]));
        let det = a.dot(b.cross(c));
        if det.abs() <= MIN_RELATIVE_VOLUME * a.length() * b.length() * c.length() {
            return Err(PeriodicError::InvalidCell);
        }
        let dual_scaled = [b.cross(c), c.cross(a), a.cross(b)].map(|v| divide(v, det));
        Ok(Self {
            basis,
            scale,
            dual_scaled,
        })
    }

    pub fn basis(&self) -> [DVec3; 3] {
        self.basis
    }

    /// Cell lengths (Å), interaxial angles α(b,c), β(c,a), γ(a,b) (degrees),
    /// and unsigned volume (Å³). Work with scaled vectors for stable angles.
    pub fn parameters(&self) -> Option<([f64; 3], [f64; 3], f64)> {
        let [a, b, c] = std::array::from_fn(|i| divide(self.basis[i], self.scale[i]));
        let lengths = [a, b, c].map(DVec3::length);
        let angle = |u: DVec3, v: DVec3| u.cross(v).length().atan2(u.dot(v)).to_degrees();
        let angles = [angle(b, c), angle(c, a), angle(a, b)];
        let lengths = std::array::from_fn(|i| lengths[i] * self.scale[i]);
        let volume = self.basis[0].dot(self.basis[1].cross(self.basis[2])).abs();
        (lengths.iter().all(|v| v.is_finite()) && volume.is_finite() && volume > 0.0)
            .then_some((lengths, angles, volume))
    }

    /// Cartesian basis of a displayed supercell, not a mutation of the source basis.
    pub fn supercell_basis(&self, grid: ReplicaGrid) -> [DVec3; 3] {
        let repeats = grid.repeats();
        std::array::from_fn(|i| self.basis[i] * f64::from(repeats[i]))
    }

    /// Coordinates are not wrapped. Values outside [0,1) are kept as supplied.
    pub fn fractional_to_cartesian(&self, fractional: DVec3) -> Option<DVec3> {
        let [a, b, c] = self.basis;
        finite(a * fractional.x + b * fractional.y + c * fractional.z)
    }

    pub fn cartesian_to_fractional(&self, cartesian: DVec3) -> Option<DVec3> {
        if !cartesian.is_finite() {
            return None;
        }
        finite(DVec3::from_array(std::array::from_fn(|i| {
            self.dual_scaled[i].dot(cartesian) / self.scale[i]
        })))
    }

    pub fn translation(&self, image: [u32; 3]) -> Option<DVec3> {
        self.fractional_to_cartesian(DVec3::from_array(image.map(f64::from)))
    }
}

fn finite(point: DVec3) -> Option<DVec3> {
    point.is_finite().then_some(point)
}

fn divide(v: DVec3, by: f64) -> DVec3 {
    DVec3::new(v.x / by, v.y / by, v.z / by)
}

/// Zero-based image lattice [i,j,k]; i runs fastest, then j, then k.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplicaGrid {
    repeats: [u32; 3],
    count: u64,
}

impl ReplicaGrid {
    pub fn new(repeats: [u32; 3]) -> Result<Self, PeriodicError> {
        if repeats.contains(&0) {
            return Err(PeriodicError::ZeroRepetition);
        }
        let count = repeats
            .into_iter()
            .try_fold(1_u64, |n, r| n.checked_mul(u64::from(r)))
            .ok_or(PeriodicError::CountOverflow)?;
        Ok(Self { repeats, count })
    }

    pub fn repeats(&self) -> [u32; 3] {
        self.repeats
    }

    pub fn replica_count(&self) -> u64 {
        self.count
    }

    pub fn index(&self, image: [u32; 3]) -> Option<u64> {
        let [nx, ny, nz] = self.repeats;
        let [i, j, k] = image;
        if i >= nx || j >= ny || k >= nz {
            return None;
        }
        let [i, j, k] = image.map(u64::from);
        let [nx, ny, _] = self.repeats.map(u64::from);
        // Construction already proved nx*ny*nz fits. Bounds above make this < count.
        Some(i + nx * (j + ny * k))
    }

    pub fn image(&self, replica_index: u64) -> Option<[u32; 3]> {
        if replica_index >= self.count {
            return None;
        }
        let [nx, ny, _] = self.repeats.map(u64::from);
        let row = replica_index / nx;
        Some([
            (replica_index % nx) as u32,
            (row % ny) as u32,
            (row / ny) as u32,
        ])
    }
}

/// Stable identity of an image of one source atom. The source index is its
/// canonical zero-based row ordinal, not a rendered slot or a replicated id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ReplicaId {
    pub source_index: usize,
    pub image: [u32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PeriodicAtom {
    pub id: ReplicaId,
    pub point: DVec3,
    pub element: Element,
}

/// Constant-sized description of a periodic supercell. Lookup preserves the
/// original Cartesian source positions and elements; only the image is translated.
#[derive(Debug, Clone, Copy)]
pub struct PeriodicView<'a> {
    source: &'a Structure,
    cell: PeriodicCell,
    grid: ReplicaGrid,
    source_count: u64,
    atom_count: u64,
}

impl<'a> PeriodicView<'a> {
    pub fn new(
        source: &'a Structure,
        repeats: [u32; 3],
        maximum_atoms: u64,
    ) -> Result<Self, PeriodicError> {
        if source.is_empty() {
            return Err(PeriodicError::EmptySource);
        }
        let cell = PeriodicCell::new(source.cell.ok_or(PeriodicError::MissingCell)?)?;
        let grid = ReplicaGrid::new(repeats)?;
        let source_count = u64::try_from(source.len()).map_err(|_| PeriodicError::CountOverflow)?;
        let atom_count = grid
            .replica_count()
            .checked_mul(source_count)
            .ok_or(PeriodicError::CountOverflow)?;
        if atom_count > maximum_atoms {
            return Err(PeriodicError::AtomLimit {
                requested: atom_count,
                limit: maximum_atoms,
            });
        }
        // Bound all offset combinations at the eight corner images. No scan of
        // the source or supercell is needed.
        for bits in 0..8u32 {
            let image = std::array::from_fn(|axis| {
                if bits & (1_u32 << axis) != 0 {
                    repeats[axis] - 1
                } else {
                    0
                }
            });
            cell.translation(image)
                .ok_or(PeriodicError::TranslationOverflow)?;
        }
        Ok(Self {
            source,
            cell,
            grid,
            source_count,
            atom_count,
        })
    }

    pub fn cell(&self) -> PeriodicCell {
        self.cell
    }

    pub fn source(&self) -> &'a Structure {
        self.source
    }

    pub fn grid(&self) -> ReplicaGrid {
        self.grid
    }

    pub fn atom_count(&self) -> u64 {
        self.atom_count
    }

    /// Dense virtual ordering: image-index first, source-index within that image.
    pub fn index(&self, address: ReplicaId) -> Option<u64> {
        let source_index = u64::try_from(address.source_index).ok()?;
        if source_index >= self.source_count {
            return None;
        }
        Some(self.grid.index(address.image)? * self.source_count + source_index)
    }

    pub fn address(&self, index: u64) -> Option<ReplicaId> {
        if index >= self.atom_count {
            return None;
        }
        Some(ReplicaId {
            source_index: (index % self.source_count) as usize,
            image: self.grid.image(index / self.source_count)?,
        })
    }

    pub fn translation(&self, image: [u32; 3]) -> Option<DVec3> {
        self.grid.index(image)?;
        self.cell.translation(image)
    }

    pub fn atom(&self, id: ReplicaId) -> Option<PeriodicAtom> {
        let point = *self.source.positions().get(id.source_index)?;
        let element = *self.source.elements().get(id.source_index)?;
        let offset = self.translation(id.image)?;
        let point = if id.image == [0; 3] {
            point // Preserve the exact source row, including signed zero.
        } else {
            finite(point + offset)?
        };
        Some(PeriodicAtom { id, point, element })
    }

    pub fn atom_at(&self, index: u64) -> Option<PeriodicAtom> {
        self.atom(self.address(index)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lattice_parameters_and_supercell_preserve_basis_conventions() {
        let cell = PeriodicCell::new([
            DVec3::new(2.0, 0.0, 0.0),
            DVec3::new(1.0, 3.0, 0.0),
            DVec3::new(-1.0, 1.0, 4.0),
        ])
        .unwrap();
        let (lengths, angles, volume) = cell.parameters().unwrap();
        for (actual, expected) in lengths
            .into_iter()
            .zip([2.0, 10.0_f64.sqrt(), 18.0_f64.sqrt()])
        {
            assert!((actual - expected).abs() < 1e-12);
        }
        for (actual, cosine) in angles.into_iter().zip([
            2.0 / 180.0_f64.sqrt(),
            -1.0 / 18.0_f64.sqrt(),
            1.0 / 10.0_f64.sqrt(),
        ]) {
            assert!((actual - cosine.acos().to_degrees()).abs() < 1e-12);
        }
        assert_eq!(volume, 24.0);
        let grid = ReplicaGrid::new([2, 3, 4]).unwrap();
        let supercell = PeriodicCell::new(cell.supercell_basis(grid)).unwrap();
        assert_eq!(supercell.parameters().unwrap().2, 576.0);
        let image = [1, 2, 3];
        let world = DVec3::new(1.0, 2.0, 2.0) + cell.translation(image).unwrap();
        assert!(cell
            .cartesian_to_fractional(world)
            .unwrap()
            .abs_diff_eq(DVec3::new(1.5, 2.5, 3.5), 1e-12));
    }

    #[test]
    fn left_handed_basis_keeps_positive_cell_volume() {
        let cell = PeriodicCell::new([DVec3::X, DVec3::Y, -DVec3::Z]).unwrap();
        assert_eq!(cell.parameters(), Some(([1.0; 3], [90.0; 3], 1.0)));
    }

    use crate::structure::{parse_crystal_json, parse_xyz};

    const EXAMPLE: &str = r#"{
        "lattice":{"matrix":[[2,0,0],[1,3,0],[0.5,0.25,4]]},
        "sites":[
          {"xyz":[20,-2,1],"species":[{"element":"Li","occu":1}]},
          {"xyz":[-0.0,2,1],"species":[{"element":"O","occu":1}]}
        ]}"#;

    #[test]
    fn skewed_columns_and_source_ids_are_preserved() {
        let source = parse_crystal_json(EXAMPLE).unwrap();
        let scene = PeriodicView::new(&source, [2, 4, 3], 48).unwrap();
        let id = ReplicaId {
            source_index: 0,
            image: [1, 2, 1],
        };
        assert_eq!(
            scene.translation(id.image),
            Some(DVec3::new(4.5, 6.25, 4.0))
        );
        let atom = scene.atom(id).unwrap();
        assert_eq!(atom.point, DVec3::new(24.5, 4.25, 5.0));
        assert_eq!(atom.id, id);
        assert_eq!(atom.element.symbol(), "Li");
        assert_eq!(scene.atom_at(scene.index(id).unwrap()), Some(atom));
        assert_eq!(source.positions()[0], DVec3::new(20.0, -2.0, 1.0));
        assert_eq!(
            scene.atom_at(1).unwrap().point.x.to_bits(),
            source.positions()[1].x.to_bits()
        );
    }

    #[test]
    fn triclinic_fractional_round_trip_and_scale_independent_validation() {
        let skew = [
            DVec3::new(2.0, 0.0, 0.0),
            DVec3::new(1.0, 3.0, 0.0),
            DVec3::new(0.5, 0.25, 4.0),
        ];
        for scale in [1.0e-100, 1.0, 1.0e100] {
            let cell = PeriodicCell::new(skew.map(|col| col * scale)).unwrap();
            let fraction = DVec3::new(-2.125, 0.51, 1.75);
            let cartesian = cell.fractional_to_cartesian(fraction).unwrap();
            let restored = cell.cartesian_to_fractional(cartesian).unwrap();
            assert!((restored - fraction).abs().max_element() < 1.0e-12);
        }
        assert!(matches!(
            PeriodicCell::new([DVec3::X, DVec3::Y, DVec3::new(1.0, 1.0, 1.0e-15)]),
            Err(PeriodicError::InvalidCell)
        ));
        assert!(matches!(
            PeriodicCell::new([DVec3::X, DVec3::Y, DVec3::splat(f64::NAN)]),
            Err(PeriodicError::InvalidCell)
        ));
        assert!(PeriodicCell::new([DVec3::X, DVec3::Y, -DVec3::Z]).is_ok());
    }

    #[test]
    fn replica_and_atom_mappings_are_bijective_and_checked() {
        let source = parse_crystal_json(EXAMPLE).unwrap();
        let scene = PeriodicView::new(&source, [3, 4, 5], 120).unwrap();
        for index in 0..scene.atom_count() {
            assert_eq!(scene.index(scene.address(index).unwrap()), Some(index));
        }
        let grid = scene.grid();
        assert_eq!(grid.index([2, 3, 4]), Some(59));
        assert_eq!(grid.image(59), Some([2, 3, 4]));
        assert_eq!(grid.index([3, 0, 0]), None);
        assert_eq!(scene.atom_at(120), None);
        let bad = ReplicaId {
            source_index: 2,
            image: [0, 0, 0],
        };
        assert_eq!(scene.index(bad), None);
        assert_eq!(scene.atom(bad), None);
    }

    #[test]
    fn large_counts_cost_no_copies_and_overflow_is_rejected() {
        let source = parse_crystal_json(EXAMPLE).unwrap();
        let r = [100, 100, 500];
        let scene = PeriodicView::new(&source, r, 10_000_000).unwrap();
        assert!(std::ptr::eq(scene.source(), &source));
        assert_eq!(scene.atom_count(), 10_000_000);
        let last = scene.atom_at(9_999_999).unwrap();
        assert_eq!(last.id.image, [99, 99, 499]);
        assert_eq!(last.id.source_index, 1);
        assert_eq!(last.element.symbol(), "O");
        assert_eq!(source.len(), 2);
        assert!(matches!(
            PeriodicView::new(&source, r, 9_999_999),
            Err(PeriodicError::AtomLimit {
                requested: 10_000_000,
                limit: 9_999_999
            })
        ));
        assert_eq!(
            ReplicaGrid::new([u32::MAX; 3]),
            Err(PeriodicError::CountOverflow)
        );
        let wide = ReplicaGrid::new([u32::MAX, u32::MAX, 1]).unwrap();
        assert_eq!(
            wide.image(wide.replica_count() - 1),
            Some([u32::MAX - 1, u32::MAX - 1, 0])
        );
        assert!(matches!(
            PeriodicView::new(&source, [u32::MAX, u32::MAX, 1], u64::MAX),
            Err(PeriodicError::CountOverflow)
        ));
        assert_eq!(
            ReplicaGrid::new([1, 0, 1]),
            Err(PeriodicError::ZeroRepetition)
        );
        let molecule = parse_xyz("1\nno cell\nC 0 0 0\n").unwrap();
        assert!(matches!(
            PeriodicView::new(&molecule, [1; 3], 5),
            Err(PeriodicError::MissingCell)
        ));
        let mut extreme = parse_crystal_json(EXAMPLE).unwrap();
        extreme.cell = Some([DVec3::X * f64::MAX, DVec3::Y, DVec3::Z]);
        assert!(matches!(
            PeriodicView::new(&extreme, [3, 1, 1], 6),
            Err(PeriodicError::TranslationOverflow)
        ));
    }
}
