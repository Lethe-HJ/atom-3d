//! A virtual supercell never copies all atoms, nor derives coordinates from a
//! shader index. Real imported base records are authoritative.
use super::{CellEdit, Crystal, Image, Site, MAX_SITES};
use crate::periodic::{PeriodicCell, PeriodicError, ReplicaGrid};
use glam::DVec3;

/// A durable selection uses the symmetry-expanded base record, not its
/// asymmetric source row or the flattened wire ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CifReplicaKey {
    pub base_record: usize,
    pub offset: [u32; 3],
}

#[derive(Debug)]
pub struct CifReplicas<'a> {
    source: &'a Crystal,
    images: &'a [Image],
    cell: PeriodicCell,
    grid: ReplicaGrid,
    rows: u64,
}

impl<'a> CifReplicas<'a> {
    pub fn new(
        source: &'a Crystal,
        edited: Option<&'a CellEdit>,
        repeats: [u32; 3],
        maximum_rows: u64,
    ) -> Result<Self, PeriodicError> {
        let (images, cell) = if let Some(edit) = edited {
            if !std::ptr::eq(source, edit.source()) {
                return Err(PeriodicError::MismatchedSource);
            }
            (edit.images(), edit.cell())
        } else {
            (&source.images[..], PeriodicCell::new(source.cell)?)
        };
        if images.is_empty() {
            return Err(PeriodicError::EmptySource);
        }
        let grid = ReplicaGrid::new(repeats)?;
        let rows = grid
            .replica_count()
            .checked_mul(images.len() as u64)
            .ok_or(PeriodicError::CountOverflow)?;
        if rows > maximum_rows {
            return Err(PeriodicError::AtomLimit {
                requested: rows,
                limit: maximum_rows,
            });
        }
        let result = Self {
            source,
            images,
            cell,
            grid,
            rows,
        };
        if !result.basis().iter().all(|v| v.is_finite()) {
            return Err(PeriodicError::TranslationOverflow);
        }
        Ok(result)
    }

    /// Includes separate coincident species and zero occupancy records.
    pub fn row_count(&self) -> u64 {
        self.rows
    }

    pub(crate) fn has_declared_bond_geometry(&self) -> bool {
        self.source.has_declared_bond_geometry
    }

    pub fn can_reopen_by_row_count(&self) -> bool {
        // The export layer must also check the 32 MiB byte cap.
        self.rows <= MAX_SITES as u64
    }

    pub fn basis(&self) -> [DVec3; 3] {
        self.cell.supercell_basis(self.grid)
    }

    pub fn wire_id(&self, key: CifReplicaKey) -> Option<u64> {
        if key.base_record >= self.images.len() {
            return None;
        }
        Some(self.grid.index(key.offset)? * self.images.len() as u64 + key.base_record as u64)
    }

    pub fn key(&self, wire_id: u64) -> Option<CifReplicaKey> {
        let n = self.images.len() as u64;
        Some(CifReplicaKey {
            base_record: (wire_id % n) as usize,
            offset: self.grid.image(wire_id / n)?,
        })
    }

    pub fn site(&self, key: CifReplicaKey) -> Option<&'a Site> {
        self.grid.index(key.offset)?;
        let image = self.images.get(key.base_record)?;
        self.source.sites.get(image.source_site as usize)
    }

    pub fn cartesian(&self, key: CifReplicaKey) -> Option<DVec3> {
        self.grid.index(key.offset)?;
        let fraction = self.images.get(key.base_record)?.fractional;
        self.cell
            .fractional_to_cartesian(fraction + DVec3::from_array(key.offset.map(f64::from)))
    }

    pub fn fractional(&self, key: CifReplicaKey) -> Option<DVec3> {
        self.grid.index(key.offset)?;
        let fraction = self.images.get(key.base_record)?.fractional;
        Some(
            (fraction + DVec3::from_array(key.offset.map(f64::from)))
                / DVec3::from_array(self.grid.repeats().map(f64::from)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cif::Parser;

    fn parse(input: &[u8]) -> std::rc::Rc<Crystal> {
        let mut parser = Parser::default();
        parser.push(input).unwrap();
        std::rc::Rc::new(parser.finish().unwrap())
    }

    #[test]
    fn stable_cell_offsets_outlive_resizing_and_wire_id_changes() {
        let source = parse(include_bytes!(
            "../../tests/fixtures/cif-shifted-inversion.cif"
        ));
        let a = CifReplicas::new(&source, None, [2, 2, 1], 100).unwrap();
        let b = CifReplicas::new(&source, None, [3, 2, 1], 100).unwrap();
        let original = a.key(2).unwrap();
        assert_eq!(original.offset, [0, 1, 0]);
        assert_eq!(b.key(2).unwrap().offset, [2, 0, 0]);
        assert_eq!(b.wire_id(original), Some(3));
        assert_eq!(a.cartesian(original), b.cartesian(original));
        let reduced = CifReplicas::new(&source, None, [3, 1, 1], 100).unwrap();
        assert!(reduced.wire_id(original).is_none());
        assert!(reduced.cartesian(original).is_none());
        assert!(a.key(a.row_count()).is_none());
    }

    #[test]
    fn skew_cell_mapping_and_reopen_capacity_are_independent() {
        let source = parse(include_bytes!(
            "../../tests/fixtures/cif-shifted-inversion.cif"
        ));
        let edit = CellEdit::from_crystal(
            &source,
            [6.0, 5.0, 4.0],
            [85.0, 95.0, 120.0],
            crate::cif::CellCoordinates::KeepFractional,
        )
        .unwrap();
        let another = parse(include_bytes!(
            "../../tests/fixtures/cif-shifted-inversion.cif"
        ));
        assert!(matches!(
            CifReplicas::new(&another, Some(&edit), [1; 3], 100),
            Err(PeriodicError::MismatchedSource)
        ));
        let replica = CifReplicas::new(&source, Some(&edit), [100, 100, 100], 1_000_000).unwrap();
        assert_eq!(replica.row_count(), 1_000_000);
        assert!(!replica.can_reopen_by_row_count());
        assert!(CifReplicas::new(&source, Some(&edit), [100, 100, 100], 999_999).is_err());
        let key = replica.key(999_999).unwrap();
        let actual = replica.cartesian(key).unwrap();
        let basis = PeriodicCell::new(replica.basis()).unwrap();
        let expected = basis
            .fractional_to_cartesian(replica.fractional(key).unwrap())
            .unwrap();
        assert!(actual.abs_diff_eq(expected, 1e-10));
        assert_eq!(replica.site(key).unwrap().label, source.sites[0].label);
    }
}
