//! Explicit P1 output with a hard reopen budget. This layer does not select,
//! open, or overwrite browser or OS files.
use super::{fail, CifReplicas, Error, MAX_FILE_BYTES};
use crate::periodic::PeriodicCell;
use std::fmt::Write;

pub const P1_EXPORT_ROWS: u64 = 512;

/// An immutable export of one geometry/grid revision. The entire output is
/// checked for row and byte limits before any output target is opened.
pub struct P1Export<'a> {
    replicas: CifReplicas<'a>,
    plan: P1Plan,
}

/// An already measured export plan. It is valid only for the exact immutable
/// revision that prepared it. The WASM host invalidates it on edits and resizes.
#[derive(Clone)]
pub(crate) struct P1Plan {
    header: String,
    bytes: usize,
}
impl<'a> P1Export<'a> {
    pub fn prepare(replicas: CifReplicas<'a>) -> Result<Self, Error> {
        if replicas.has_declared_bond_geometry() {
            return Err(fail(
                "derived CIF cannot preserve file-declared bond geometry",
            ));
        }
        if !replicas.can_reopen_by_row_count() {
            return Err(fail("derived CIF exceeds the 100,000-row reopen limit"));
        }
        let basis = replicas.basis();
        let (lengths, angles, _) = PeriodicCell::new(basis)
            .ok()
            .and_then(|p| p.parameters())
            .ok_or_else(|| fail("derived CIF has invalid lattice parameters"))?;
        // Standard CIF parameters implicitly orient a along +x and b in the
        // xy plane. Check the written basis reconstructs the selected geometry
        // and remains within the reader's allowed metric.
        let regenerated = super::basis_from_parameters(lengths, angles)?;
        if std::iter::zip(basis, regenerated)
            .any(|(a, b)| (a - b).abs().max_element() > a.abs().max_element() * 1e-11)
        {
            return Err(fail(
                "derived CIF basis cannot be reproduced by cell lengths and angles",
            ));
        }
        let [a, b, c] = lengths;
        let [alpha, beta, gamma] = angles;
        let header = format!("data_atom3d_derived\n# Explicit sites, not a symmetry determination.\n_cell_length_a {a:e}\n_cell_length_b {b:e}\n_cell_length_c {c:e}\n_cell_angle_alpha {alpha:e}\n_cell_angle_beta {beta:e}\n_cell_angle_gamma {gamma:e}\n_space_group_name_H-M_alt 'P 1'\n_space_group_IT_number 1\n_space_group_symop_operation_xyz 'x,y,z'\nloop_\n_atom_site_label\n_atom_site_type_symbol\n_atom_site_fract_x\n_atom_site_fract_y\n_atom_site_fract_z\n_atom_site_occupancy\n");
        let mut plan = Self {
            replicas,
            plan: P1Plan { header, bytes: 0 },
        };
        let mut row = String::with_capacity(128);
        let mut bytes = plan.plan.header.len();
        for i in 0..plan.row_count() {
            plan.write_row(&mut row, i)?;
            bytes = bytes
                .checked_add(row.len())
                .filter(|&n| n <= MAX_FILE_BYTES)
                .ok_or_else(|| fail("derived CIF exceeds the 32 MiB reopen limit"))?;
            row.clear();
        }
        plan.plan.bytes = bytes;
        Ok(plan)
    }

    #[cfg(all(target_arch = "wasm32", feature = "wasm-structure"))]
    pub(crate) fn into_plan(self) -> P1Plan {
        self.plan
    }

    #[cfg(all(target_arch = "wasm32", feature = "wasm-structure"))]
    pub(crate) fn from_plan(replicas: CifReplicas<'a>, plan: &P1Plan) -> Self {
        Self {
            replicas,
            plan: plan.clone(),
        }
    }

    pub fn row_count(&self) -> u64 {
        self.replicas.row_count()
    }

    pub fn byte_count(&self) -> usize {
        self.plan.bytes
    }

    pub fn chunk(&self, from: u64) -> Result<Vec<u8>, Error> {
        if from >= self.row_count() || from % P1_EXPORT_ROWS != 0 {
            return Err(fail("invalid derived CIF export offset"));
        }
        let mut out = String::new();
        if from == 0 {
            out.push_str(&self.plan.header);
        }
        for row in from..(from + P1_EXPORT_ROWS).min(self.row_count()) {
            self.write_row(&mut out, row)?;
        }
        Ok(out.into_bytes())
    }

    fn write_row(&self, out: &mut String, row: u64) -> Result<(), Error> {
        let key = self
            .replicas
            .key(row)
            .ok_or_else(|| fail("invalid derived CIF row"))?;
        let site = self
            .replicas
            .site(key)
            .ok_or_else(|| fail("invalid derived CIF site"))?;
        // Assembly/group labels can imply correlations between multiple cells.
        // Until we model that explicitly, never silently discard or replicate
        // those restraints. Coincident occupancies without labels do round-trip.
        if site.disorder_assembly.is_some() || site.disorder_group.is_some() {
            return Err(fail(
                "export does not yet support explicit CIF disorder assemblies or groups",
            ));
        }
        let p = self
            .replicas
            .fractional(key)
            .ok_or_else(|| fail("invalid derived CIF coordinate"))?;
        if p.min_element() < 0. || p.max_element() >= 1. {
            return Err(fail("derived CIF coordinates would wrap on reopen"));
        }
        let [x, y, z] = p.to_array();
        let ty = &site.type_symbol;
        let label = site.element.symbol();
        let occupancy = site.occupancy;
        writeln!(
            out,
            "{label}{} {ty} {x:e} {y:e} {z:e} {occupancy:e}",
            row + 1
        )
        .expect("writing to String cannot fail");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cif::{Crystal, Parser};

    fn parse(text: &[u8]) -> Crystal {
        let mut parser = Parser::default();
        for chunk in text.chunks(17) {
            parser.push(chunk).unwrap();
        }
        parser.finish().unwrap()
    }

    fn mixed() -> Crystal {
        let template = include_str!("../../tests/fixtures/cif-shifted-inversion.cif");
        parse(
            template
                .replace("_space_group_IT_number 2", "_space_group_IT_number 1")
                .replace("\n'1/2-x,-y,-z'", "")
                .replace(
                    "C1 C 0.25 0 0 1",
                    "Sn1 Sn .25 .2 .3 .9\nIn1 In .25 .2 .3 .0672\nO1 O .125 .1 .4 0",
                )
                .as_bytes(),
        )
    }

    #[test]
    fn stream_round_trip_preserves_skew_sites_and_zero_or_mixed_occupancies() {
        let source = mixed();
        let replicas = CifReplicas::new(&source, None, [11, 9, 3], 200_000).unwrap();
        let exporter = P1Export::prepare(replicas).unwrap();
        let parts: Vec<_> = (0..exporter.row_count())
            .step_by(P1_EXPORT_ROWS as usize)
            .map(|row| exporter.chunk(row).unwrap())
            .collect();
        assert_eq!(parts.len(), 2);
        let payload = parts.concat();
        assert_eq!(payload.len(), exporter.byte_count());
        let reopened = parse(&payload);
        assert_eq!(reopened.declared_number, Some(1));
        assert_eq!(reopened.images.len(), 891);
        for (id, image) in reopened.images.iter().enumerate() {
            let key = exporter.replicas.key(id as u64).unwrap();
            let original = exporter.replicas.site(key).unwrap();
            let reopened_site = &reopened.sites[image.source_site as usize];
            assert_eq!(reopened_site.occupancy, original.occupancy);
            assert_eq!(reopened_site.type_symbol, original.type_symbol);
            let point = reopened.cartesian(image.fractional);
            assert!(point.abs_diff_eq(exporter.replicas.cartesian(key).unwrap(), 1e-10));
        }
        assert!(exporter.chunk(1).is_err());
        assert!(exporter.chunk(2 * P1_EXPORT_ROWS).is_err());
    }

    #[test]
    fn refuses_to_drop_file_bonds_even_on_a_derived_repeat() {
        let raw = include_str!("../../tests/fixtures/cif-shifted-inversion.cif");
        let tagged = format!("{raw}\nloop_\n_geom_bond_atom_site_label_1\n_geom_bond_atom_site_label_2\n_geom_bond_site_symmetry_2\nC1 C1 1_455\n");
        let source = parse(tagged.as_bytes());
        let denied = P1Export::prepare(CifReplicas::new(&source, None, [2, 1, 1], 100).unwrap());
        assert_eq!(
            denied.err().unwrap().reason,
            "derived CIF cannot preserve file-declared bond geometry"
        );
        let clean = parse(raw.as_bytes());
        assert!(P1Export::prepare(CifReplicas::new(&clean, None, [2, 1, 1], 100).unwrap()).is_ok());
    }

    #[test]
    fn bare_inapplicable_disorder_columns_do_not_block_export() {
        let raw = include_str!("../../tests/fixtures/cif-shifted-inversion.cif");
        let edited = |value: &str| {
            raw.replace(
                "C1 C 0.25 0 0 1",
                &format!("_atom_site_disorder_assembly\n_atom_site_disorder_group\nC1 C 0.25 0 0 1 . {value}"),
            )
        };
        let absent = parse(edited(".").as_bytes());
        assert!(P1Export::prepare(CifReplicas::new(&absent, None, [1; 3], 100).unwrap()).is_ok());

        let literal = parse(edited("'.'").as_bytes());
        assert!(P1Export::prepare(CifReplicas::new(&literal, None, [1; 3], 100).unwrap()).is_err());

        let mut parser = Parser::default();
        assert!(parser.push(edited("?").as_bytes()).is_err());
    }

    #[test]
    fn rejects_oversized_and_disorder_assemblies_before_producing_output() {
        let mut source = mixed();
        let replicas = CifReplicas::new(&source, None, [34, 34, 34], 200_000).unwrap();
        assert!(P1Export::prepare(replicas).is_err());
        source.sites[0].disorder_assembly = Some("A".into());
        let replicas = CifReplicas::new(&source, None, [2, 3, 4], 200_000).unwrap();
        assert!(P1Export::prepare(replicas).is_err());
    }
}
