//! Bounded adapter for independent ExtXYZ slab files. Refuse unsupported
//! properties rather than silently stripping chemistry, results or topology.
//! No file system or browser side effects; the caller owns file selection.
use crate::{
    cif::{oxidation, type_element, MAX_FILE_BYTES},
    extxyz::{self, PropertyKind},
    interface_match::{
        self, InterfaceGeometry, InterfaceInput, Match, Matches, Side, SurfaceFrame,
    },
    structure::Element,
    xyz_stream::XyzStream,
};
use glam::DVec3;
use std::{collections::HashSet, fmt::Write, rc::Rc};

#[derive(Clone, Debug)]
struct BulkSource {
    image: i64,
    site: i64,
    operation: i64,
    translation: [i64; 3],
}
#[derive(Clone, Debug)]
struct Atom {
    element: Element,
    source_type: Rc<str>,
    id: Option<i64>,
    oxidation: Option<i64>,
    bulk: Option<BulkSource>,
}
pub(crate) struct SlabFile {
    basis: [DVec3; 3],
    positions: Vec<DVec3>,
    atoms: Vec<Atom>,
}
impl SlabFile {
    pub(crate) fn input(&self) -> InterfaceInput<'_> {
        InterfaceInput {
            basis: self.basis,
            pbc: [true, true, false],
            positions: &self.positions,
        }
    }
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_FILE_BYTES {
            return Err("Interface slab file exceeds 32 MiB.".into());
        }
        let text =
            std::str::from_utf8(bytes).map_err(|_| "Interface slab must be UTF-8 ExtXYZ.")?;
        let count = text
            .lines()
            .next()
            .and_then(|s| {
                s.trim_start_matches('\u{feff}')
                    .trim()
                    .parse::<usize>()
                    .ok()
            })
            .filter(|&n| (1..=100_000).contains(&n))
            .ok_or("Interface slab must declare 1–100,000 sites.")?;
        let mut parser = XyzStream::extended();
        let mut positions = Vec::with_capacity(count);
        let mut elements = Vec::with_capacity(count);
        parser
            .feed(bytes, |_, p, e| {
                positions.push(p);
                elements.push(e);
            })
            .map_err(|e| e.to_string())?;
        parser
            .finish(|_, p, e| {
                positions.push(p);
                elements.push(e);
            })
            .map_err(|e| e.to_string())?;
        let header = parser.header().ok_or("Missing ExtXYZ slab header.")?;
        if header.pbc != Some([true, true, false]) {
            return Err("Interface requires an explicit PBC T T F slab.".into());
        }
        let basis = header.lattice.ok_or("Interface slab has no lattice.")?;
        // Only the published slab-copy fields and simple ordered slab inputs
        // are supported. Reject calculated forces/energies, arbitrary columns
        // and other semantics rather than carrying them into changed geometry.
        if header.metadata.iter().any(|m| {
            !matches!(
                m.name.as_str(),
                "atom3d_slab_padding" | "atom3d_slab_nuclear_gap"
            )
        }) {
            return Err("Interface slab contains unsupported metadata.".into());
        }
        use PropertyKind::{Integer as I, Real as R, String as S};
        for prop in header.properties() {
            let expected = match prop.name.as_str() {
                "species" | "cif_type" => (S, 1),
                "pos" => (R, 3),
                "id" | "oxidation_state" | "source_image" | "source_site" | "source_operation" => {
                    (I, 1)
                }
                "bulk_translation" => (I, 3),
                _ => {
                    return Err(format!(
                        "Unsupported interface input property: {}",
                        prop.name
                    ))
                }
            };
            if (prop.kind, prop.width) != expected {
                return Err("Interface input property type or width is invalid.".into());
            }
        }
        let metadata = [
            "source_image",
            "source_site",
            "source_operation",
            "bulk_translation",
        ];
        let has_bulk = metadata.iter().all(|name| header.property(name).is_some());
        if !has_bulk && metadata.iter().any(|name| header.property(name).is_some()) {
            return Err("Incomplete source slab provenance.".into());
        }
        let get = |name: &str| header.property(name).map(|v| v.offset);
        let mut atoms = Vec::with_capacity(count);
        let origin = header.origin.unwrap_or(DVec3::ZERO);
        let mut types: HashSet<Rc<str>> = HashSet::new();
        let mut fields = Vec::with_capacity(header.column_count());
        for (row, (&element, pos)) in elements.iter().zip(&mut positions).enumerate() {
            *pos -= origin;
            let [a, b] = parser
                .source_row_range(row as u32)
                .ok_or("Missing source row information.")?;
            let raw = text
                .get(a as usize..b as usize)
                .ok_or("Invalid source row range.")?;
            fields.clear();
            fields.extend(raw.split_ascii_whitespace());
            let token = |name: &str| get(name).and_then(|i| fields.get(i).copied());
            let integer = |name: &str| token(name).and_then(|v| v.parse::<i64>().ok());
            let source_type = token("cif_type").unwrap_or(element.symbol());
            if type_element(source_type) != Some(element) {
                return Err("Interface slab element disagrees with its CIF type.".into());
            }
            let state = integer("oxidation_state");
            if oxidation(source_type).is_some_and(|v| Some(v) != state) {
                return Err(
                    "Interface slab CIF type disagrees with its declared oxidation state.".into(),
                );
            }
            let bulk = if has_bulk {
                let image = integer("source_image")
                    .filter(|v| *v >= 0)
                    .ok_or("Invalid source image.")?;
                let site = integer("source_site")
                    .filter(|v| *v >= 0)
                    .ok_or("Invalid source site.")?;
                let operation = integer("source_operation")
                    .filter(|v| *v >= 0)
                    .ok_or("Invalid source operation.")?;
                let offset = get("bulk_translation").unwrap();
                let mut translation = [0; 3];
                for (j, v) in translation.iter_mut().enumerate() {
                    *v = fields
                        .get(offset + j)
                        .and_then(|x| x.parse().ok())
                        .ok_or("Invalid bulk translation.")?;
                }
                Some(BulkSource {
                    image,
                    site,
                    operation,
                    translation,
                })
            } else {
                None
            };
            let source_type = if let Some(t) = types.get(source_type) {
                Rc::clone(t)
            } else {
                let t: Rc<str> = source_type.into();
                types.insert(Rc::clone(&t));
                t
            };
            atoms.push(Atom {
                element,
                source_type,
                id: parser.source_id(row as u32),
                oxidation: state,
                bulk,
            });
        }
        let file = Self {
            basis,
            positions,
            atoms,
        };
        let frame = SurfaceFrame::new(basis[0], basis[1])?;
        interface_match::slab_extents(file.input(), frame)?;
        let inverse = frame.lattice.inverse();
        let mut unique = HashSet::with_capacity(count);
        for &p in &file.positions {
            let f = inverse * glam::DVec2::new(p.dot(frame.x), p.dot(frame.y));
            let wrap = |v: f64| match v.rem_euclid(1.) {
                0. | 1. => 0.,
                y => y,
            };
            let z = p.dot(frame.normal);
            if !unique.insert([
                wrap(f.x).to_bits(),
                wrap(f.y).to_bits(),
                if z == 0. {
                    0.0f64.to_bits()
                } else {
                    z.to_bits()
                },
            ]) {
                return Err("Interface slab has coincident periodic sites.".into());
            }
        }
        Ok(file)
    }
}

pub(crate) struct InterfaceCopy {
    pub geometry: InterfaceGeometry,
    pub extxyz: String,
}

pub(crate) fn search(
    s: &SlabFile,
    f: &SlabFile,
    max_determinant: u32,
    max_strain: f64,
) -> Result<Matches, &'static str> {
    // A partial oxidation column in the combined file would coerce unknown
    // states to zero in the current ExtXYZ schema, so refuse that mixture.
    let all = s.atoms.iter().chain(&f.atoms);
    if all.clone().any(|a| a.oxidation.is_some()) && all.clone().any(|a| a.oxidation.is_none()) {
        return Err("Interface requires either all declared or all unknown oxidation states.");
    }
    let s_frame = SurfaceFrame::new(s.basis[0], s.basis[1])?;
    let f_frame = SurfaceFrame::new(f.basis[0], f.basis[1])?;
    interface_match::find_bounded(
        s_frame.lattice,
        f_frame.lattice,
        max_determinant,
        max_strain,
        [s.atoms.len(), f.atoms.len()],
    )
}

pub(crate) fn prepare(
    substrate: &SlabFile,
    film: &SlabFile,
    chosen: Match,
    gap: f64,
    padding: f64,
) -> Result<InterfaceCopy, String> {
    let all = substrate.atoms.iter().chain(&film.atoms);
    let has_oxidation = all.clone().any(|a| a.oxidation.is_some());
    if has_oxidation && all.clone().any(|a| a.oxidation.is_none()) {
        return Err("Interface cannot mix declared and unknown oxidation states.".into());
    }
    let geometry =
        interface_match::assemble(substrate.input(), film.input(), chosen, gap, padding)?;
    let mut out = format!("{}\nLattice=\"", geometry.sites.len());
    let mut first = true;
    for x in geometry.basis.iter().flat_map(|v| v.to_array()) {
        if !first {
            out.push(' ');
        }
        first = false;
        write!(out, "{x:e}").unwrap();
    }
    // The generated ID fits common ExtXYZ int32 readers. The opaque
    // original signed-64 provenance ID is exact decimal text: ASE 3.26
    // uses int32 for I columns and rejects even an unrelated wide ID.
    // source_has_id distinguishes the absent-ID sentinel "0" from real IDs.
    out.push_str("\" Properties=species:S:1:pos:R:3:id:I:1:cif_type:S:1:source_side:S:1:source_row:I:1:source_has_id:L:1:source_id_decimal:S:1:source_has_bulk:L:1:source_image:I:1:source_site:I:1:source_operation:I:1:bulk_translation:I:3:interface_translation:I:2");
    if has_oxidation {
        out.push_str(":oxidation_state:I:1");
    }
    let [[sa, sc], [sb, sd]] = chosen.substrate_transform.0;
    let [[fa, fc], [fb, fd]] = chosen.film_transform.0;
    let [lo, hi] = chosen.deformation.strain;
    let rotation = chosen.deformation.rotation.to_degrees();
    // These are derivation-time provenance, not recalculated properties of
    // the interface after subsequent edits. Matrix values are column-major.
    writeln!(out," pbc=\"T T F\" atom3d_interface_source_gap={gap:e} atom3d_interface_source_padding={padding:e} atom3d_interface_strain_side=film atom3d_interface_source_substrate_transform=\"{sa} {sc} {sb} {sd}\" atom3d_interface_source_film_transform=\"{fa} {fc} {fb} {fd}\" atom3d_interface_source_principal_strain=\"{lo:e} {hi:e}\" atom3d_interface_source_rotation_degrees={rotation:e}").unwrap();
    extxyz::parse_extxyz_header(out.lines().nth(1).unwrap()).map_err(|e| e.to_string())?;
    let none = BulkSource {
        image: 0,
        site: 0,
        operation: 0,
        translation: [0; 3],
    };
    for (i, row) in geometry.sites.iter().enumerate() {
        let (file, side) = match row.side {
            Side::Substrate => (substrate, "substrate"),
            Side::Film => (film, "film"),
        };
        let atom = &file.atoms[row.source_row];
        let [x, y, z] = row.position.to_array();
        let bulk = atom.bulk.as_ref().unwrap_or(&none);
        let [a, b, c] = bulk.translation;
        let [u, v] = row.source_translation;
        write!(
            out,
            "{} {x:e} {y:e} {z:e} {} {} {side} {} {} {} {} {} {} {} {a} {b} {c} {u} {v}",
            atom.element.symbol(),
            i + 1,
            atom.source_type,
            row.source_row,
            if atom.id.is_some() { "T" } else { "F" },
            atom.id.unwrap_or(0),
            if atom.bulk.is_some() { "T" } else { "F" },
            bulk.image,
            bulk.site,
            bulk.operation
        )
        .unwrap();
        if has_oxidation {
            write!(out, " {}", atom.oxidation.unwrap()).unwrap();
        }
        out.push('\n');
        if out.len() > MAX_FILE_BYTES {
            return Err("Interface copy exceeds its 32 MiB output limit.".into());
        }
    }
    Ok(InterfaceCopy {
        geometry,
        extxyz: out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(s: &str) -> SlabFile {
        SlabFile::parse(s.as_bytes()).unwrap()
    }
    #[test]
    fn actual_extxyz_slab_copy_to_interface_reopens_all_chemistry_and_provenance() {
        let s="2\nLattice=\"1 0 0 0 1 0 .4 .3 8\" Properties=species:S:1:pos:R:3:id:I:1:cif_type:S:1:source_image:I:1:source_site:I:1:source_operation:I:1:bulk_translation:I:3:oxidation_state:I:1 pbc=\"T T F\" atom3d_slab_padding=5 atom3d_slab_nuclear_gap=7\nFe .125 .375 1 9223372036854775805 Fe2+ 1 2 3 -1 0 0 2\nO .5 .25 2 -72 O2- 4 5 6 0 1 0 -2\n";
        let f="2\nLattice=\"1 0 0 .3333333333333333 1 0 .4 .3 8\" Properties=species:S:1:pos:R:3:oxidation_state:I:1 pbc=\"T T F\"\nFe .21 .375 2 2\nO .7 .125 4 -2\n";
        let a = parse(s);
        let b = parse(f);
        assert!(search(&a, &b, 2, 0.).unwrap().candidates.is_empty());
        let m = search(&a, &b, 3, 0.).unwrap().candidates[0];
        let copy = prepare(&a, &b, m, 2.5, 10.).unwrap();
        assert_eq!(copy.geometry.sites.len(), 12);
        let mut parser = XyzStream::extended();
        let mut rows = Vec::new();
        for bytes in copy.extxyz.as_bytes().chunks(23) {
            parser.feed(bytes, |_, p, e| rows.push((p, e))).unwrap();
        }
        parser.finish(|_, p, e| rows.push((p, e))).unwrap();
        assert_eq!(parser.header().unwrap().pbc, Some([true, true, false]));
        assert_eq!(parser.header().unwrap().lattice, Some(copy.geometry.basis));
        for (i, (&(_, e), g)) in rows.iter().zip(&copy.geometry.sites).enumerate() {
            let file = if g.side == Side::Substrate { &a } else { &b };
            assert_eq!(e, file.atoms[g.source_row].element);
            assert_eq!(rows[i].0, g.position);
            assert_eq!(parser.source_id(i as u32), Some(i as i64 + 1));
        }
        assert!(copy
            .extxyz
            .contains("substrate 0 T 9223372036854775805 T 1 2 3 -1 0 0"));
        assert!(copy.extxyz.contains("film 0 F 0 F 0 0 0 0 0 0"));
        assert_eq!(
            parser.oxidation_signs().unwrap(),
            &[1, 1, 1, -1, -1, -1, 1, 1, 1, -1, -1, -1]
        );
        assert_eq!(a.positions[0], DVec3::new(0.125, 0.375, 1.));
        assert_eq!(b.positions[0], DVec3::new(0.21, 0.375, 2.));
    }
    #[test]
    fn exact_original_ids_extxyz_interop_fixture() {
        let s = "4\nLattice=\"2 0 0 .5 2 0 .2 .3 8\" Properties=species:S:1:pos:R:3:id:I:1 pbc=\"T T F\"\nFe .2 .3 1 2147483648\nO .4 .5 2 9007199254740993\nC .6 .7 3 -9223372036854775808\nSi .8 .9 4 17\n";
        let f = "1\nLattice=\"2 0 0 .5 2 0 0 0 8\" Properties=species:S:1:pos:R:3 pbc=\"T T F\"\nC .1 .2 3\n";
        let a = parse(s);
        let b = parse(f);
        let m = search(&a, &b, 1, 0.).unwrap().candidates[0];
        let copy = prepare(&a, &b, m, 2.5, 10.).unwrap();
        assert_eq!(copy.geometry.sites.len(), 5);
        assert_eq!(copy.geometry.pbc, [true, true, false]);
        let mut parser = XyzStream::extended();
        let mut rows = Vec::new();
        parser
            .feed(copy.extxyz.as_bytes(), |_, p, e| rows.push((p, e)))
            .unwrap();
        parser.finish(|_, p, e| rows.push((p, e))).unwrap();
        let header = parser.header().unwrap();
        assert_eq!(
            header.property("source_id_decimal").unwrap().kind,
            PropertyKind::String
        );
        assert!(header.property("source_id").is_none());
        let id_offset = header.property("source_id_decimal").unwrap().offset;
        let flag_offset = header.property("source_has_id").unwrap().offset;
        let fields = copy
            .extxyz
            .lines()
            .skip(2)
            .map(|line| line.split_ascii_whitespace().collect::<Vec<_>>())
            .collect::<Vec<_>>();
        let expected = [
            "2147483648",
            "9007199254740993",
            "-9223372036854775808",
            "17",
            "0",
        ];
        for (i, ((row, atom), id)) in fields
            .iter()
            .zip(&copy.geometry.sites)
            .zip(expected)
            .enumerate()
        {
            assert_eq!(row[id_offset], id);
            assert_eq!(
                row[flag_offset],
                if atom.side == Side::Substrate {
                    "T"
                } else {
                    "F"
                }
            );
            assert_eq!(parser.source_id(i as u32), Some(i as i64 + 1));
            assert_eq!(rows[i].0, atom.position);
        }
        assert_eq!(header.lattice, Some(copy.geometry.basis));
        assert_eq!(header.pbc, Some([true, true, false]));
        if let Some(path) = std::env::var_os("ATOM3D_INTERFACE_ASE_FIXTURE") {
            use std::io::Write as _;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .unwrap();
            file.write_all(copy.extxyz.as_bytes()).unwrap();
        }
    }
    #[test]
    fn rejects_unsupported_input_semantics_and_preserves_origin() {
        let data="1\nLattice=\"1 0 0 0 1 0 0 0 4\" Origin=\"2 3 4\" Properties=species:S:1:pos:R:3 pbc=\"T T F\"\nC 2.25 3.5 5\n";
        let a = parse(data);
        assert_eq!(a.positions[0], DVec3::new(0.25, 0.5, 1.));
        assert!(SlabFile::parse(data.replace("T T F", "T T T").as_bytes()).is_err());
        assert!(SlabFile::parse(data.replace(" pbc=", " energy=1 pbc=").as_bytes()).is_err());
        let bad = data
            .replace("pos:R:3", "pos:R:3:force:R:3")
            .replace("3.5 5", "3.5 5 1 2 3");
        assert!(SlabFile::parse(bad.as_bytes()).is_err());
        let ionic = data
            .replace("pos:R:3", "pos:R:3:oxidation_state:I:1")
            .replace("3.5 5", "3.5 5 2");
        assert!(search(&a, &parse(&ionic), 1, 0.).is_err());
        assert!(search(&a, &a, 1, 0.).unwrap().candidates.len() > 0);
    }
}
