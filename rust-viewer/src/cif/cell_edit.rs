//! A derived cell edit keeps every expanded site, not just the asymmetric unit.
use super::{basis_from_parameters, fail, Crystal, Error, Image};
use crate::periodic::PeriodicCell;
use glam::DVec3;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellCoordinates {
    KeepFractional,
    KeepCartesian,
}

/// Owns only the replacement geometry. The source document and its reported
/// symmetry, type symbols, occupancies and disorder metadata remain immutable.
/// Original operation indices in `Image` are provenance only. The edited
/// structure is represented by explicit P1 rows, not assigned a space group.
#[derive(Debug)]
pub struct CellEdit {
    source: Rc<Crystal>,
    cell: PeriodicCell,
    images: Vec<Image>,
}

impl CellEdit {
    /// Apply to a complete imported geometry. Return an atomic result or an
    /// error: no partial update may enter the editor's revision history.
    pub fn from_crystal(
        crystal: &Rc<Crystal>,
        lengths: [f64; 3],
        angles: [f64; 3],
        mode: CellCoordinates,
    ) -> Result<Self, Error> {
        Self::from_geometry(
            Rc::clone(crystal),
            crystal.cell,
            &crystal.images,
            lengths,
            angles,
            mode,
        )
    }

    /// Apply another edit to the current derived geometry, never reapply
    /// original symmetry operations to one source record.
    pub fn edit(
        &self,
        lengths: [f64; 3],
        angles: [f64; 3],
        mode: CellCoordinates,
    ) -> Result<Self, Error> {
        Self::from_geometry(
            Rc::clone(&self.source),
            self.cell.basis(),
            &self.images,
            lengths,
            angles,
            mode,
        )
    }

    fn from_geometry(
        source: Rc<Crystal>,
        old_basis: [DVec3; 3],
        old_images: &[Image],
        lengths: [f64; 3],
        angles: [f64; 3],
        mode: CellCoordinates,
    ) -> Result<Self, Error> {
        let new_basis = basis_from_parameters(lengths, angles)?;
        let cell = PeriodicCell::new(new_basis).map_err(|_| fail("invalid edited CIF cell"))?;
        let old_cell = PeriodicCell::new(old_basis).map_err(|_| fail("invalid source CIF cell"))?;
        let images = old_images
            .iter()
            .map(|image| {
                let fractional = match mode {
                    CellCoordinates::KeepFractional => image.fractional,
                    CellCoordinates::KeepCartesian => {
                        let old_position = old_cell
                            .fractional_to_cartesian(image.fractional)
                            .ok_or_else(|| fail("nonfinite source CIF position"))?;
                        // Restore numerical negatives near zero only. Do not
                        // wrap high coordinates back to a different Cartesian
                        // point on CIF reopen.
                        let fraction = cell
                            .cartesian_to_fractional(old_position)
                            .ok_or_else(|| fail("nonfinite edited CIF position"))?;
                        let corrected = DVec3::from_array(fraction.to_array().map(|v| {
                            if (-32.0 * f64::EPSILON..0.0).contains(&v) {
                                0.0
                            } else {
                                v
                            }
                        }));
                        if corrected.min_element() < 0.0 || corrected.max_element() >= 1.0 {
                            return Err(fail(
                                "keep-Cartesian would put sites outside the edited cell",
                            ));
                        }
                        let back = cell
                            .fractional_to_cartesian(corrected)
                            .ok_or_else(|| fail("nonfinite edited CIF position"))?;
                        if (back - old_position).abs().max_element()
                            > 1e-10 * old_position.abs().max_element().max(1e-6)
                        {
                            return Err(fail(
                                "edited CIF cell cannot preserve Cartesian coordinates accurately",
                            ));
                        }
                        corrected
                    }
                };
                Ok(Image {
                    fractional,
                    ..*image
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(Self {
            source,
            cell,
            images,
        })
    }

    pub fn source(&self) -> &Crystal {
        &self.source
    }

    pub fn cell(&self) -> PeriodicCell {
        self.cell
    }

    pub fn images(&self) -> &[Image] {
        &self.images
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cif::Parser;

    const ANGLES: [f64; 3] = [90.0; 3];
    const SOURCE: &[u8] = br#"data_fourfold
_cell_length_a 4
_cell_length_b 4
_cell_length_c 6
_cell_angle_alpha 90
_cell_angle_beta 90
_cell_angle_gamma 90
_space_group_it_number 75
loop_
_space_group_symop_operation_xyz
'x,y,z'
'-y,x,z'
'-x,-y,z'
'y,-x,z'
loop_
_atom_site_label
_atom_site_type_symbol
_atom_site_fract_x
_atom_site_fract_y
_atom_site_fract_z
_atom_site_occupancy
Si1 Si .25 0 .25 .8
"#;

    fn source() -> Rc<Crystal> {
        let mut parser = Parser::default();
        parser.push(SOURCE).unwrap();
        Rc::new(parser.finish().unwrap())
    }

    fn cartesian(edition: &CellEdit, index: usize) -> DVec3 {
        edition
            .cell()
            .fractional_to_cartesian(edition.images()[index].fractional)
            .unwrap()
    }

    #[test]
    fn stretching_keeps_all_four_expanded_sites_in_the_chosen_coordinates() {
        let origin = source();
        let fixed = CellEdit::from_crystal(
            &origin,
            [8., 4., 6.],
            ANGLES,
            CellCoordinates::KeepCartesian,
        )
        .unwrap();
        let scaled = CellEdit::from_crystal(
            &origin,
            [8., 4., 6.],
            ANGLES,
            CellCoordinates::KeepFractional,
        )
        .unwrap();
        let expected = [[1., 0., 1.5], [0., 1., 1.5], [3., 0., 1.5], [0., 3., 1.5]];
        assert_eq!(origin.images.len(), 4);
        assert_eq!(origin.declared_number, Some(75));
        assert_eq!(origin.sites[0].occupancy, 0.8);
        for (row, xyz) in expected.into_iter().enumerate() {
            let before = DVec3::from_array(xyz);
            assert!(cartesian(&fixed, row).abs_diff_eq(before, 1e-12));
            assert!(cartesian(&scaled, row).abs_diff_eq(before * DVec3::new(2., 1., 1.), 1e-12));
            assert_eq!(fixed.images()[row].operation, origin.images[row].operation);
            assert_eq!(
                fixed.images()[row].source_site,
                origin.images[row].source_site
            );
        }
    }

    #[test]
    fn rejects_impossible_metric_and_outside_cell_without_wrapping() {
        let origin = source();
        assert!(CellEdit::from_crystal(
            &origin,
            [4., 4., 6.],
            [30., 30., 120.],
            CellCoordinates::KeepFractional
        )
        .is_err());
        assert!(CellEdit::from_crystal(
            &origin,
            [2., 4., 6.],
            ANGLES,
            CellCoordinates::KeepCartesian
        )
        .is_err());
        assert!(CellEdit::from_crystal(
            &origin,
            [f64::NAN, 4., 6.],
            ANGLES,
            CellCoordinates::KeepCartesian
        )
        .is_err());
        assert!(origin
            .cartesian(origin.images[2].fractional)
            .abs_diff_eq(DVec3::new(3., 0., 1.5), 1e-12));
    }

    #[test]
    fn history_swaps_geometry_atomically_and_failed_edit_keeps_redo() {
        let mut history = CellHistory::new(source());
        assert!(!history
            .apply([4., 4., 6.], ANGLES, CellCoordinates::KeepFractional)
            .unwrap());
        assert!(!history.can_undo());
        assert!(history
            .apply([8., 4., 6.], ANGLES, CellCoordinates::KeepCartesian)
            .unwrap());
        let edited = history.edited().unwrap().cell().basis();
        assert!(history.undo());
        assert!(history.edited().is_none());
        assert_eq!(history.source().declared_number, Some(75));
        assert!(history
            .apply([2., 4., 6.], ANGLES, CellCoordinates::KeepCartesian)
            .is_err());
        assert!(history.can_redo());
        assert!(history.redo());
        assert_eq!(history.edited().unwrap().cell().basis(), edited);
        assert!(history.undo());
        assert!(history
            .apply([6., 6., 6.], ANGLES, CellCoordinates::KeepFractional)
            .unwrap());
        assert!(!history.can_redo());
    }

    #[test]
    fn successive_edits_start_from_the_current_expanded_geometry() {
        let origin = source();
        let fixed = CellEdit::from_crystal(
            &origin,
            [8., 4., 6.],
            ANGLES,
            CellCoordinates::KeepCartesian,
        )
        .unwrap();
        let doubled = fixed
            .edit([16., 8., 12.], ANGLES, CellCoordinates::KeepFractional)
            .unwrap();
        for row in 0..origin.images.len() {
            assert_eq!(
                doubled.images()[row].fractional,
                fixed.images()[row].fractional
            );
            assert!(cartesian(&doubled, row).abs_diff_eq(cartesian(&fixed, row) * 2.0, 1e-12));
        }
    }
}

/// Bounded undo/redo for complete geometry revisions. None is the imported
/// document (including its verified file operations). Committing or restoring
/// a revision changes the basis and all its base records together.
#[derive(Debug)]
pub struct CellHistory {
    source: Rc<Crystal>,
    current: Option<CellEdit>,
    undo: std::collections::VecDeque<Option<CellEdit>>,
    redo: Vec<Option<CellEdit>>,
    limit: usize,
}

impl CellHistory {
    pub fn new(source: Rc<Crystal>) -> Self {
        const MAX_EDITED_IMAGE_BYTES: usize = 64 * 1024 * 1024;
        const MAX_HISTORY: usize = 32;
        let revision_bytes = source
            .images
            .len()
            .saturating_mul(std::mem::size_of::<Image>())
            .max(1);
        // One extra active geometry is retained in addition to the history;
        // imported geometry is shared, never duplicated in the history.
        let limit = (MAX_EDITED_IMAGE_BYTES / revision_bytes)
            .saturating_sub(1)
            .clamp(1, MAX_HISTORY);
        Self {
            source,
            current: None,
            undo: Default::default(),
            redo: Vec::new(),
            limit,
        }
    }

    pub fn source(&self) -> &Crystal {
        &self.source
    }

    pub fn edited(&self) -> Option<&CellEdit> {
        self.current.as_ref()
    }

    pub fn apply(
        &mut self,
        lengths: [f64; 3],
        angles: [f64; 3],
        mode: CellCoordinates,
    ) -> Result<bool, Error> {
        let old = self
            .current
            .as_ref()
            .map_or(self.source.cell, |edit| edit.cell().basis());
        if basis_from_parameters(lengths, angles)? == old {
            return Ok(false);
        }
        let next = match &self.current {
            None => CellEdit::from_crystal(&self.source, lengths, angles, mode)?,
            Some(current) => current.edit(lengths, angles, mode)?,
        };
        self.undo.push_back(self.current.replace(next));
        if self.undo.len() > self.limit {
            self.undo.pop_front();
        }
        self.redo.clear();
        Ok(true)
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop_back() else {
            return false;
        };
        self.redo
            .push(std::mem::replace(&mut self.current, previous));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo
            .push_back(std::mem::replace(&mut self.current, next));
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}
