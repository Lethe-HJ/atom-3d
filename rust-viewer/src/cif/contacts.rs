//! Screen ordered CIF coordination contacts, not authoritative chemical bonds.
use super::CellHistory;
use crate::{
    bonds::{radius, MIN_DISTANCE, TOLERANCE},
    periodic::PeriodicCell,
    periodic_index::build_candidates,
    periodic_neighbors::{GeometricNeighbor, NeighborError, NeighborGeometry},
};
use glam::DVec3;

const TRIAL_LIMIT: u32 = 2_000_000;
const EDGE_LIMIT: usize = 200_000;
const COINCIDENT_ANGSTROM: f64 = 1.0e-7;

#[derive(Debug, PartialEq, Eq)]
pub enum ContactUnavailable {
    FileBondGeometry,
    DisorderOrPartialOccupancy,
    CoincidentSites,
    UntabulatedElement,
    Geometry(NeighborError),
}

impl From<NeighborError> for ContactUnavailable {
    fn from(reason: NeighborError) -> Self {
        Self::Geometry(reason)
    }
}

/// Interpret only the sign encoded in an existing accepted CIF type symbol.
/// No oxidation state is inferred from composition, coordinates or label.
fn declared_sign(symbol: &str) -> i8 {
    let suffix = symbol.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    if suffix.is_empty() {
        return 0;
    }
    let magnitude = suffix.trim_matches(['+', '-']);
    // A plain trailing sign has the accepted CIF interpretation ±1.
    if !magnitude.is_empty() && magnitude.bytes().all(|c| c == b'0') {
        return 0;
    }
    if suffix.starts_with('+') || suffix.ends_with('+') {
        1
    } else if suffix.starts_with('-') || suffix.ends_with('-') {
        -1
    } else {
        0
    }
}

pub fn eligible(history: &CellHistory) -> Result<(), ContactUnavailable> {
    let source = history.source();
    if source.has_declared_bond_geometry {
        return Err(ContactUnavailable::FileBondGeometry);
    }
    if source.sites.iter().any(|s| {
        s.disorder_group.is_some()
            || s.disorder_assembly.is_some()
            || (s.occupancy > 0. && s.occupancy < 1.)
    }) {
        return Err(ContactUnavailable::DisorderOrPartialOccupancy);
    }
    if source
        .sites
        .iter()
        .any(|s| s.occupancy > 0. && radius(s.element) <= 0.)
    {
        return Err(ContactUnavailable::UntabulatedElement);
    }
    Ok(())
}

/// Calculated over the full ordered base cell, not the drawn or repeated
/// snapshot. Cache by cell geometry revision, never by camera/repeat count.
/// A refusal means no result; callers can keep the CIF viewer active.
pub fn compute(history: &CellHistory) -> Result<Vec<GeometricNeighbor>, ContactUnavailable> {
    eligible(history)?;
    let source = history.source();
    let image_data = history.edited().map_or(&source.images[..], |e| e.images());
    let cell = match history.edited() {
        Some(edit) => edit.cell(),
        None => PeriodicCell::new(source.cell).map_err(|_| NeighborError::NumericalRange)?,
    };
    let chemistry: Vec<_> = image_data
        .iter()
        .map(|image| {
            let site = &source.sites[image.source_site as usize];
            (
                radius(site.element),
                declared_sign(&site.type_symbol),
                site.occupancy > 0.,
            )
        })
        .collect();
    let coordinates: Vec<Option<DVec3>> = image_data
        .iter()
        .zip(&chemistry)
        .map(|(image, &(_, _, visible))| visible.then_some(image.fractional))
        .collect();
    let biggest_radius = chemistry
        .iter()
        .filter(|x| x.2)
        .map(|x| x.0)
        .fold(0., f64::max);
    if biggest_radius == 0. {
        return Ok(Vec::new());
    }
    let geometry = NeighborGeometry::new(
        cell,
        [true; 3],
        TOLERANCE * (biggest_radius + biggest_radius),
    )?;
    let mut graph = build_candidates(&geometry, &coordinates, TRIAL_LIMIT, EDGE_LIMIT)?;
    if graph
        .edges
        .iter()
        .any(|n| n.distance_angstrom < COINCIDENT_ANGSTROM)
    {
        return Err(ContactUnavailable::CoincidentSites);
    }
    graph.edges.retain(|n| {
        let [a, b] = n.edge.sites();
        let (ra, sa, _) = chemistry[a];
        let (rb, sb, _) = chemistry[b];
        // Existing coordination display heuristic: avoid same-sign ionic
        // contacts only when both signs are supplied. Still not a bond order.
        (sa == 0 || sa != sb)
            && (MIN_DISTANCE..=TOLERANCE * (ra + rb)).contains(&n.distance_angstrom)
    });
    Ok(graph.edges)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cif::{CellCoordinates, Parser};
    use std::rc::Rc;

    fn ordered(rows: &str, suffix: &str) -> CellHistory {
        let content = format!(
            "data_seam\n_cell_length_a 20\n_cell_length_b 10\n_cell_length_c 10\n_cell_angle_alpha 90\n_cell_angle_beta 90\n_cell_angle_gamma 90\n_space_group_IT_number 1\nloop_\n_atom_site_label\n_atom_site_type_symbol\n_atom_site_fract_x\n_atom_site_fract_y\n_atom_site_fract_z\n_atom_site_occupancy\n{rows}\n{suffix}\n"
        );
        let mut parser = Parser::default();
        // Chunk boundaries must not bypass detection of a file bond loop.
        for chunk in content.as_bytes().chunks(17) {
            parser.push(chunk).unwrap();
        }
        CellHistory::new(Rc::new(parser.finish().unwrap()))
    }

    #[test]
    fn keeps_ordered_crossing_excludes_same_sign_and_updates_for_new_basis() {
        let mut cell = ordered(
            "P1 P5+ .04 .5 .5 1\nO1 O2- .96 .5 .5 1\nO2 O-2 .96 .61 .5 1\nX1 O2- .065 .5 .5 0",
            "",
        );
        let graph = compute(&cell).unwrap();
        assert_eq!(graph.len(), 2);
        assert!(graph.iter().all(|n| n.edge.shift() == [-1, 0, 0]));
        let first = graph.iter().find(|n| n.edge.sites() == [0, 1]).unwrap();
        assert!((first.distance_angstrom - 1.6).abs() < 1e-12);
        cell.apply([40., 10., 10.], [90.; 3], CellCoordinates::KeepFractional)
            .unwrap();
        assert!(compute(&cell).unwrap().is_empty());
        assert!(cell.undo());
        assert_eq!(compute(&cell).unwrap(), graph);
    }

    #[test]
    fn never_substitutes_inference_for_declared_bonds_or_ambiguous_occupancy() {
        let points = "C1 C .04 .5 .5 1\nO1 O .96 .5 .5 1";
        let declared = ordered(
            points,
            "loop_\n_GEOM_BOND_ATOM_SITE_LABEL_1\n_geom_bond_atom_site_label_2\nC1 O1",
        );
        assert_eq!(
            compute(&declared),
            Err(ContactUnavailable::FileBondGeometry)
        );
        let mmcif_style = ordered(points, "_geom_bond.distance 1.6");
        assert_eq!(
            compute(&mmcif_style),
            Err(ContactUnavailable::FileBondGeometry)
        );
        let partial = ordered("C1 C .04 .5 .5 .5\nO1 O .96 .5 .5 1", "");
        assert_eq!(
            compute(&partial),
            Err(ContactUnavailable::DisorderOrPartialOccupancy)
        );
        let overlap = ordered("C1 C .04 .5 .5 1\nO1 O .04 .5 .5 1", "");
        assert_eq!(compute(&overlap), Err(ContactUnavailable::CoincidentSites));
        let unknown = ordered("Og1 Og .04 .5 .5 1\nO1 O .96 .5 .5 1", "");
        assert_eq!(
            compute(&unknown),
            Err(ContactUnavailable::UntabulatedElement)
        );
    }
}
