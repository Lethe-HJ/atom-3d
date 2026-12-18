//! Strict Extended XYZ header subset. Does not parse or discard frame data.
//!
//! Accepts whitespace-separated key=value pairs, bare tokens, and double
//! quoted strings (escaped double quotes and backslashes). Property descriptors
//! are preserved in file order with their original absolute column offsets.

use glam::DVec3;
use std::{collections::HashSet, fmt, ops::Range};

pub const MAX_EXTXYZ_HEADER_BYTES: usize = 64 * 1024;
pub const MAX_EXTXYZ_COLUMNS: usize = 1024;
const MAX_ABS_COORDINATE: f64 = 1.0e12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyKind {
    String,
    Integer,
    Real,
    Logical,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub name: String,
    pub kind: PropertyKind,
    pub offset: usize,
    pub width: usize,
}

impl Property {
    pub fn columns(&self) -> Range<usize> {
        self.offset..self.offset + self.width
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    pub name: String,
    /// Decoded text. Interpretation and type conversion of non-standard keys
    /// belong to their callers; the header parser never drops them.
    pub value: String,
    pub quoted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtXyzHeader {
    /// File-order basis vectors a, b, c (columns of the lattice matrix).
    pub lattice: Option<[DVec3; 3]>,
    /// Optional OVITO-style Cartesian cell origin in Å.
    pub origin: Option<DVec3>,
    /// Explicit flags only; a missing key has no inferred default here.
    pub pbc: Option<[bool; 3]>,
    properties: Vec<Property>,
    /// Ordered, unrecognized metadata. Typed standard fields live above.
    pub metadata: Vec<Metadata>,
    column_count: usize,
    species_offset: usize,
    position_offset: usize,
}

impl ExtXyzHeader {
    pub fn properties(&self) -> &[Property] {
        &self.properties
    }

    pub fn property(&self, name: &str) -> Option<&Property> {
        self.properties.iter().find(|p| p.name == name)
    }

    pub fn column_count(&self) -> usize {
        self.column_count
    }

    pub fn species_offset(&self) -> usize {
        self.species_offset
    }

    pub fn position_offset(&self) -> usize {
        self.position_offset
    }

    /// Recognized simulation outputs describe the original geometry, not
    /// an edited one. Treat prefixed/suffixed labels as results, too.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn has_computed_results(&self) -> bool {
        fn result_key(name: &str) -> bool {
            name.to_ascii_lowercase()
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|part| {
                    matches!(
                        part,
                        "energy"
                            | "energies"
                            | "force"
                            | "forces"
                            | "stress"
                            | "stresses"
                            | "virial"
                            | "virials"
                            | "hessian"
                            | "dipole"
                            | "dipoles"
                            | "gradient"
                            | "gradients"
                            | "pressure"
                            | "potentialenergy"
                            | "kineticenergy"
                            | "polarization"
                            | "polarizability"
                            | "magmom"
                            | "magmoms"
                            | "charges"
                            | "charge"
                            | "q"
                            | "velocity"
                            | "velocities"
                            | "momentum"
                            | "momenta"
                    )
                })
        }
        self.metadata.iter().any(|m| result_key(&m.name))
            || self
                .properties
                .iter()
                .any(|p| p.name != "formal_charge" && result_key(&p.name))
    }

    /// Read only the declared position triplet. The caller retains the original
    /// columns and is responsible for validating/preserving other properties.
    pub fn position_from_columns(&self, fields: &[&str]) -> Result<DVec3, ExtXyzError> {
        if fields.len() != self.column_count {
            return Err(ExtXyzError::RowWidth {
                expected: self.column_count,
                actual: fields.len(),
            });
        }
        let mut xyz = [0.0; 3];
        for (axis, value) in xyz.iter_mut().enumerate() {
            let column = self.position_offset + axis;
            *value = finite_coordinate(fields[column])
                .ok_or(ExtXyzError::BadCoordinate { column: column + 1 })?;
        }
        Ok(DVec3::from_array(xyz))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtXyzError {
    Header {
        offset: usize,
        message: String,
    },
    RowWidth {
        expected: usize,
        actual: usize,
    },
    /// The source-file column, 1-based.
    BadCoordinate {
        column: usize,
    },
}

impl fmt::Display for ExtXyzError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header { offset, message } => {
                write!(f, "ExtXYZ header byte {}: {message}", offset + 1)
            }
            Self::RowWidth { expected, actual } => {
                write!(f, "ExtXYZ row has {actual} columns, expected {expected}")
            }
            Self::BadCoordinate { column } => {
                write!(f, "Invalid ExtXYZ coordinate at source column {column}")
            }
        }
    }
}

impl std::error::Error for ExtXyzError {}

fn problem(offset: usize, message: impl Into<String>) -> ExtXyzError {
    ExtXyzError::Header {
        offset,
        message: message.into(),
    }
}

fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn finite_coordinate(token: &str) -> Option<f64> {
    token
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && v.abs() <= MAX_ABS_COORDINATE)
}

struct Pair<'a> {
    key: &'a str,
    offset: usize,
    value_offset: usize,
    value: String,
    quoted: bool,
}

struct Lexer<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn skip_whitespace(&mut self) {
        while self
            .text
            .as_bytes()
            .get(self.pos)
            .is_some_and(|b| b.is_ascii_whitespace())
        {
            self.pos += 1;
        }
    }

    fn pair(&mut self) -> Result<Option<Pair<'a>>, ExtXyzError> {
        self.skip_whitespace();
        let offset = self.pos;
        let bytes = self.text.as_bytes();
        if offset == bytes.len() {
            return Ok(None);
        }
        while bytes
            .get(self.pos)
            .is_some_and(|b| !b.is_ascii_whitespace() && *b != b'=')
        {
            self.pos += 1;
        }
        let key = &self.text[offset..self.pos];
        if !valid_name(key) {
            return Err(problem(offset, format!("invalid metadata key {key:?}")));
        }
        self.skip_whitespace();
        if bytes.get(self.pos) != Some(&b'=') {
            return Err(problem(self.pos, format!("missing '=' after {key}")));
        }
        self.pos += 1;
        self.skip_whitespace();
        let value_offset = self.pos;
        if self.pos == bytes.len() {
            return Err(problem(value_offset, format!("missing value for {key}")));
        }

        let quoted = bytes[self.pos] == b'"';
        let value = if quoted {
            self.pos += 1;
            let mut segment = self.pos;
            let mut result = String::new();
            loop {
                match bytes.get(self.pos) {
                    Some(b'"') => {
                        result.push_str(&self.text[segment..self.pos]);
                        self.pos += 1;
                        break;
                    }
                    Some(b'\\') => {
                        result.push_str(&self.text[segment..self.pos]);
                        match bytes.get(self.pos + 1) {
                            Some(&b'"') => result.push('"'),
                            Some(&b'\\') => result.push('\\'),
                            _ => return Err(problem(self.pos, "unsupported quoted escape")),
                        }
                        self.pos += 2;
                        segment = self.pos;
                    }
                    Some(_) => self.pos += 1,
                    None => {
                        return Err(problem(
                            value_offset,
                            format!("unterminated value for {key}"),
                        ))
                    }
                }
            }
            if bytes
                .get(self.pos)
                .is_some_and(|b| !b.is_ascii_whitespace())
            {
                return Err(problem(self.pos, "expected whitespace after quoted value"));
            }
            result
        } else {
            while bytes
                .get(self.pos)
                .is_some_and(|b| !b.is_ascii_whitespace())
            {
                if matches!(
                    bytes[self.pos],
                    b'"' | b'\'' | b'{' | b'}' | b'[' | b']' | b'=' | b'\\'
                ) {
                    return Err(problem(
                        self.pos,
                        format!("unsupported unquoted value for {key}"),
                    ));
                }
                self.pos += 1;
            }
            self.text[value_offset..self.pos].to_owned()
        };
        Ok(Some(Pair {
            key,
            offset,
            value_offset,
            value,
            quoted,
        }))
    }
}

fn decode_lattice(pair: &Pair<'_>) -> Result<[DVec3; 3], ExtXyzError> {
    if !pair.quoted {
        return Err(problem(pair.value_offset, "Lattice must be double quoted"));
    }
    let mut values = [0.0; 9];
    let mut tokens = pair.value.split_ascii_whitespace();
    for (i, v) in values.iter_mut().enumerate() {
        let s = tokens
            .next()
            .ok_or_else(|| problem(pair.value_offset, "Lattice requires nine numbers"))?;
        *v = finite_coordinate(s).ok_or_else(|| {
            problem(
                pair.value_offset,
                format!("invalid Lattice component {}", i + 1),
            )
        })?;
    }
    if tokens.next().is_some() {
        return Err(problem(
            pair.value_offset,
            "Lattice requires exactly nine numbers",
        ));
    }
    let [a, b, c, d, e, f, g, h, i] = values;
    let basis = [
        DVec3::new(a, b, c),
        DVec3::new(d, e, f),
        DVec3::new(g, h, i),
    ];
    let [u, v, w] = basis.map(|axis| axis.try_normalize().unwrap_or(DVec3::ZERO));
    if u.dot(v.cross(w)).abs() <= 1.0e-12 {
        return Err(problem(
            pair.value_offset,
            "Lattice basis is singular or ill-conditioned",
        ));
    }
    Ok(basis)
}

fn decode_origin(pair: &Pair<'_>) -> Result<DVec3, ExtXyzError> {
    if !pair.quoted {
        return Err(problem(pair.value_offset, "Origin must be double quoted"));
    }
    let invalid = || {
        problem(
            pair.value_offset,
            "Origin requires three finite coordinates",
        )
    };
    let mut values = pair.value.split_ascii_whitespace();
    let mut result = [0.0; 3];
    for value in &mut result {
        *value = values
            .next()
            .and_then(finite_coordinate)
            .ok_or_else(invalid)?;
    }
    if values.next().is_some() {
        return Err(invalid());
    }
    Ok(DVec3::from_array(result))
}

fn decode_pbc(pair: &Pair<'_>) -> Result<[bool; 3], ExtXyzError> {
    if !pair.quoted {
        return Err(problem(
            pair.value_offset,
            "pbc's three flags must be double quoted",
        ));
    }
    let mut flags = [false; 3];
    let mut tokens = pair.value.split_ascii_whitespace();
    for (i, flag) in flags.iter_mut().enumerate() {
        *flag = match tokens.next() {
            Some(v) if v.eq_ignore_ascii_case("t") || v.eq_ignore_ascii_case("true") => true,
            Some(v) if v.eq_ignore_ascii_case("f") || v.eq_ignore_ascii_case("false") => false,
            Some(_) => {
                return Err(problem(
                    pair.value_offset,
                    format!("invalid pbc flag {}", i + 1),
                ))
            }
            None => return Err(problem(pair.value_offset, "pbc requires three booleans")),
        };
    }
    if tokens.next().is_some() {
        return Err(problem(
            pair.value_offset,
            "pbc requires exactly three booleans",
        ));
    }
    Ok(flags)
}

struct Schema {
    properties: Vec<Property>,
    columns: usize,
    species: usize,
    position: usize,
}

fn decode_properties(pair: &Pair<'_>) -> Result<Schema, ExtXyzError> {
    let mut tokens = pair.value.split(':');
    let mut properties = Vec::new();
    let mut names = HashSet::new();
    let mut columns = 0usize;
    let mut species = None;
    let mut position = None;
    while let Some(name) = tokens.next() {
        if !valid_name(name) {
            return Err(problem(
                pair.value_offset,
                format!("invalid property name {name:?}"),
            ));
        }
        if !names.insert(name) {
            return Err(problem(
                pair.value_offset,
                format!("duplicate property {name}"),
            ));
        }
        let kind = match tokens.next() {
            Some("S") => PropertyKind::String,
            Some("I") => PropertyKind::Integer,
            Some("R") => PropertyKind::Real,
            Some("L") => PropertyKind::Logical,
            _ => {
                return Err(problem(
                    pair.value_offset,
                    format!("property {name} has no valid S/I/R/L type"),
                ))
            }
        };
        let width = tokens
            .next()
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|n| *n > 0 && *n <= MAX_EXTXYZ_COLUMNS - columns)
            .ok_or_else(|| {
                problem(
                    pair.value_offset,
                    format!(
                        "property {name} has invalid width or exceeds {MAX_EXTXYZ_COLUMNS} columns"
                    ),
                )
            })?;
        match name {
            "species" if kind == PropertyKind::String && width == 1 => species = Some(columns),
            "species" => {
                return Err(problem(
                    pair.value_offset,
                    "required species descriptor is species:S:1",
                ))
            }
            "pos" if kind == PropertyKind::Real && width == 3 => position = Some(columns),
            "pos" => {
                return Err(problem(
                    pair.value_offset,
                    "required position descriptor is pos:R:3",
                ))
            }
            _ => {}
        }
        properties.push(Property {
            name: name.to_owned(),
            kind,
            offset: columns,
            width,
        });
        columns += width;
    }
    Ok(Schema {
        properties,
        columns,
        species: species
            .ok_or_else(|| problem(pair.value_offset, "Properties is missing species:S:1"))?,
        position: position
            .ok_or_else(|| problem(pair.value_offset, "Properties is missing pos:R:3"))?,
    })
}

pub fn parse_extxyz_header(line: &str) -> Result<ExtXyzHeader, ExtXyzError> {
    if line.len() > MAX_EXTXYZ_HEADER_BYTES {
        return Err(problem(MAX_EXTXYZ_HEADER_BYTES, "header exceeds 64 KiB"));
    }
    let line = line.strip_suffix('\r').unwrap_or(line);
    if let Some(offset) = line
        .bytes()
        .position(|b| b == b'\n' || b == b'\r' || b == 0)
    {
        return Err(problem(offset, "expected one header line"));
    }
    let mut lexer = Lexer { text: line, pos: 0 };
    let mut names = HashSet::new();
    let mut lattice = None;
    let mut origin = None;
    let mut pbc = None;
    let mut schema = None;
    let mut metadata = Vec::new();
    while let Some(pair) = lexer.pair()? {
        if !names.insert(pair.key) {
            return Err(problem(
                pair.offset,
                format!("duplicate metadata key {}", pair.key),
            ));
        }
        match pair.key {
            "Lattice" => lattice = Some(decode_lattice(&pair)?),
            "Origin" => origin = Some(decode_origin(&pair)?),
            "Properties" => schema = Some(decode_properties(&pair)?),
            "pbc" => pbc = Some((decode_pbc(&pair)?, pair.offset)),
            name => metadata.push(Metadata {
                name: name.to_owned(),
                value: pair.value,
                quoted: pair.quoted,
            }),
        }
    }
    let Schema {
        properties,
        columns,
        species,
        position,
    } = schema.ok_or_else(|| problem(0, "missing required Properties metadata"))?;
    if let Some((flags, offset)) = pbc {
        if lattice.is_none() && flags.iter().any(|&flag| flag) {
            return Err(problem(offset, "periodic pbc flags require a Lattice"));
        }
    }
    Ok(ExtXyzHeader {
        lattice,
        origin,
        pbc: pbc.map(|(flags, _)| flags),
        properties,
        metadata,
        column_count: columns,
        species_offset: species,
        position_offset: position,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_ovito_origin_without_moving_coordinates() {
        let base = r#"Lattice="2 0 0 1 3 0 -1 1 4" Properties=species:S:1:pos:R:3"#;
        assert_eq!(parse_extxyz_header(base).unwrap().origin, None);
        let header = parse_extxyz_header(&format!(r#"{base} Origin="-2 4 6e-1""#)).unwrap();
        assert_eq!(header.origin, Some(DVec3::new(-2.0, 4.0, 0.6)));
        for invalid in ["1 2", "1 2 NaN", "1 2 3 4"] {
            assert!(parse_extxyz_header(&format!(r#"{base} Origin="{invalid}""#)).is_err());
        }
    }

    #[test]
    fn prefixed_and_suffixed_outputs_remain_read_only() {
        for head in [
            "Properties=species:S:1:pos:R:3:REF_forces:R:3",
            "Properties=species:S:1:pos:R:3 DFT_energy=-12",
            "Properties=species:S:1:pos:R:3 Stress-DFT=12",
        ] {
            assert!(
                parse_extxyz_header(head).unwrap().has_computed_results(),
                "{head}"
            );
        }
        assert!(!parse_extxyz_header(r#"Properties=species:S:1:pos:R:3:formal_charge:I:1:oxidation_state:I:1:label:S:1 title="energy reference""#).unwrap().has_computed_results());
    }

    #[test]
    fn skewed_lattice_keeps_file_column_vectors_and_explicit_flags() {
        let h = parse_extxyz_header(
            r#"Lattice="4 1 2  0 5 3  0 0 6" Properties=species:S:1:pos:R:3 pbc="T F true""#,
        )
        .unwrap();
        assert_eq!(
            h.lattice,
            Some([
                DVec3::new(4.0, 1.0, 2.0),
                DVec3::new(0.0, 5.0, 3.0),
                DVec3::new(0.0, 0.0, 6.0),
            ])
        );
        assert_eq!(h.pbc, Some([true, false, true]));
        assert_eq!(h.properties()[1].columns(), 1..4);
    }

    #[test]
    fn properties_remain_ordered_and_extra_fields_and_metadata_are_visible() {
        let h = parse_extxyz_header(
            r#"Properties="charge:R:1:pos:R:3:id:I:1:species:S:1:active:L:1" reference="石英 \"A\" \\ B" step=5"#,
        )
        .unwrap();
        assert_eq!(
            (h.species_offset(), h.position_offset(), h.column_count()),
            (5, 1, 7)
        );
        assert_eq!(h.property("charge").unwrap().columns(), 0..1);
        assert_eq!(h.property("id").unwrap().columns(), 4..5);
        assert_eq!(h.property("active").unwrap().kind, PropertyKind::Logical);
        assert_eq!(h.metadata[0].value, "石英 \"A\" \\ B");
        assert_eq!(h.metadata[1].value, "5");
        assert_eq!(h.pbc, None);
        assert_eq!(
            h.position_from_columns(&["0.1", "1.2e-3", "-3", "0", "7", "Si", "T"]),
            Ok(DVec3::new(0.0012, -3.0, 0.0))
        );
        assert_eq!(
            h.position_from_columns(&["0.1", "1.2e-3", "NaN", "0", "7", "Si", "T"]),
            Err(ExtXyzError::BadCoordinate { column: 3 })
        );
        assert_eq!(
            h.position_from_columns(&["Si", "0", "0", "0"]),
            Err(ExtXyzError::RowWidth {
                expected: 7,
                actual: 4
            })
        );
    }

    #[test]
    fn rejects_incomplete_or_unbounded_schema() {
        for bad in [
            "",
            "ordinary XYZ description",
            "Properties=species:S:1",
            "Properties=species:S:1:pos:I:3",
            "Properties=species:S:1:pos:R:3:extra:Q:1",
            "Properties=species:S:1:pos:R:3:extra:R:0",
            "Properties=species:S:1:pos:R:3:extra:R:1021",
            "Properties=species:S:1:pos:R:3:extra:R",
            "Properties=species:S:1:pos:R:3:pos:R:3",
            "Properties=species:S:1:pos:R:3 Properties=species:S:1:pos:R:3",
        ] {
            assert!(parse_extxyz_header(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rejects_nonfinite_degenerate_or_incomplete_cell_and_invalid_boolean_flags() {
        for fields in [
            r#"Lattice="1 0 0 0 1 0 1 1 0""#,
            r#"Lattice="1 0 0 0 1 0 0 0 NaN""#,
            r#"Lattice="1 0 0 0 1 0 0 0 Inf""#,
            r#"Lattice="1 0 0 0 1 0 0 0 1e15""#,
            r#"Lattice="1 0 0 0 1 0 0 1""#,
            r#"Lattice="1 0 0 0 1 0 0 0 1 2""#,
            r#"Lattice="1 0 0 0 1 0 0 0 1"#,
            r#"pbc="T F""#,
            r#"pbc="F F maybe""#,
            r#"pbc="F F F F""#,
            r#"pbc="T F F""#,
        ] {
            let header = format!("Properties=species:S:1:pos:R:3 {fields}");
            assert!(parse_extxyz_header(&header).is_err(), "{header}");
        }
        let valid =
            parse_extxyz_header("Properties=species:S:1:pos:R:3 pbc=\"F f false\"\r").unwrap();
        assert_eq!(valid.pbc, Some([false; 3]));
    }
}
