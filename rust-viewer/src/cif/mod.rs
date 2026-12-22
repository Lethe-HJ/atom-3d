//! Read-only single-block CIF preview. No default space-group inference.
#[cfg(any(test, all(target_arch = "wasm32", feature = "wasm-structure")))]
pub(crate) mod analysis;
mod cell_edit;
pub mod contacts;
mod draft;
#[cfg(any(test, all(target_arch = "wasm32", feature = "wasm-structure")))]
pub(crate) mod standard_copy;
#[cfg(any(test, all(target_arch = "wasm32", feature = "wasm-structure")))]
pub(crate) mod slab_copy;
pub use draft::p1_draft;
mod export;
mod replicas;
mod symmetry;
use crate::{
    cif_lexer::{LexError, Lexer, Token},
    structure::Element as ChemicalElement,
};
pub use cell_edit::{CellCoordinates, CellEdit, CellHistory};
#[cfg(all(target_arch = "wasm32", feature = "wasm-structure"))]
pub(crate) use export::P1Plan;
pub use export::{P1Export, P1_EXPORT_ROWS};
use glam::DVec3;
pub use replicas::{CifReplicaKey, CifReplicas};
use std::{
    collections::{BTreeMap, HashSet},
    fmt,
};
pub use symmetry::Operation;
use symmetry::MAX_OPERATIONS;

pub const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
const MAX_COLUMNS: usize = 256;
const MAX_SITES: usize = 100_000;
const MAX_IMAGE_TRIALS: usize = 500_000;

#[derive(Debug)]
pub struct Site {
    pub label: String,
    pub element: ChemicalElement,
    pub type_symbol: String,
    pub fractional: DVec3,
    pub declared_multiplicity: Option<u16>,
    pub occupancy: f64,
    pub occupancy_explicit: bool,
    pub disorder_assembly: Option<String>,
    pub disorder_group: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct Image {
    pub source_site: u32,
    /// Zero-based index into the exact submitted operation order.
    pub operation: u16,
    pub fractional: DVec3,
}

#[derive(Debug)]
pub struct Crystal {
    pub name: String,
    pub cell: [DVec3; 3],
    pub declared_group: Option<String>,
    pub declared_number: Option<u16>,
    pub file_operations: bool,
    pub rounded_special_positions: bool,
    pub has_declared_bond_geometry: bool,
    pub operations: Vec<Operation>,
    pub sites: Vec<Site>,
    pub images: Vec<Image>,
}

impl Crystal {
    pub fn cartesian(&self, p: DVec3) -> DVec3 {
        self.cell[0] * p.x + self.cell[1] * p.y + self.cell[2] * p.z
    }
}

#[derive(Debug)]
pub struct Error {
    pub byte: Option<u64>,
    pub reason: &'static str,
}
impl From<LexError> for Error {
    fn from(e: LexError) -> Self {
        Self {
            byte: Some(e.offset),
            reason: e.reason,
        }
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(byte) = self.byte {
            write!(f, "CIF byte {byte}: {}", self.reason)
        } else {
            f.write_str(self.reason)
        }
    }
}
impl std::error::Error for Error {}

fn fail(reason: &'static str) -> Error {
    Error { byte: None, reason }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Field {
    A,
    B,
    C,
    Alpha,
    Beta,
    Gamma,
    Group,
    Number,
    Operation,
    Label,
    Element,
    X,
    Y,
    Z,
    Multiplicity,
    Occupancy,
    Assembly,
    Disorder,
}
use Field::*;

impl Field {
    fn get(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "_cell_length_a" => A,
            "_cell_length_b" => B,
            "_cell_length_c" => C,
            "_cell_angle_alpha" => Alpha,
            "_cell_angle_beta" => Beta,
            "_cell_angle_gamma" => Gamma,
            "_space_group_name_h-m_alt" | "_symmetry_space_group_name_h-m" => Group,
            "_space_group_it_number" | "_symmetry_int_tables_number" => Number,
            "_space_group_symop_operation_xyz" | "_symmetry_equiv_pos_as_xyz" => Operation,
            "_atom_site_label" => Label,
            "_atom_site_type_symbol" => Element,
            "_atom_site_fract_x" => X,
            "_atom_site_fract_y" => Y,
            "_atom_site_fract_z" => Z,
            "_atom_site_symmetry_multiplicity" => Multiplicity,
            "_atom_site_occupancy" => Occupancy,
            "_atom_site_disorder_assembly" => Assembly,
            "_atom_site_disorder_group" => Disorder,
            _ => return None,
        })
    }
    fn is_site(self) -> bool {
        self >= Label
    }
}

#[derive(Default)]
struct Loop {
    cols: Vec<Option<Field>>,
    row: BTreeMap<Field, String>,
    at: usize,
    reading_rows: bool,
}

#[derive(Default)]
struct Collector {
    name: Option<String>,
    pending: Option<Option<Field>>,
    loop_: Option<Loop>,
    scalars: BTreeMap<Field, String>,
    operations: Vec<Operation>,
    sites: Vec<Site>,
    saw_site_loop: bool,
    has_declared_bond_geometry: bool,
}

fn value(token: Token<'_>) -> Option<&str> {
    match token {
        Token::Quoted(s) => Some(s),
        Token::Bare(s) if !matches!(s, "." | "?") => Some(s),
        _ => None,
    }
}

pub(crate) fn type_element(symbol: &str) -> Option<ChemicalElement> {
    let prefix = symbol.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (chemical, suffix) = symbol.split_at(prefix);
    let charge_suffix = suffix
        .strip_suffix(['+', '-'])
        .or(suffix.strip_prefix(['+', '-']))
        .is_some_and(|rest| rest.len() <= 2 && rest.bytes().all(|ch| ch.is_ascii_digit()));
    ChemicalElement::parse(chemical).filter(|_| suffix.is_empty() || charge_suffix)
}

/// Only interpret an oxidation number actually declared in a type symbol.
/// A bare element is unknown, not a declaration of zero oxidation state.
pub(crate) fn oxidation(symbol: &str) -> Option<i64> {
    let suffix = symbol.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    if suffix.is_empty() {
        return None;
    }
    let sign = if suffix.contains('-') { -1 } else { 1 };
    let digits = suffix.trim_matches(['+', '-']);
    let n = if digits.is_empty() {
        1
    } else {
        digits.parse().ok()?
    };
    Some(sign * n)
}

fn number(s: &str) -> Result<f64, Error> {
    let parsed = if let Some((base, rest)) = s.split_once('(') {
        let (su, exp) = rest
            .split_once(')')
            .ok_or_else(|| fail("unclosed numeric uncertainty"))?;
        if su.is_empty()
            || !su.bytes().all(|b| b.is_ascii_digit())
            || (!exp.is_empty() && !exp.starts_with(['e', 'E']))
        {
            return Err(fail("invalid numeric uncertainty"));
        }
        if exp.is_empty() {
            base.parse()
        } else {
            format!("{base}{exp}").parse()
        }
    } else {
        s.parse()
    };
    let n: f64 = parsed.map_err(|_| fail("invalid CIF number"))?;
    if !n.is_finite() {
        return Err(fail("non-finite CIF number"));
    }
    Ok(n)
}

impl Collector {
    fn add_operator(&mut self, s: &str) -> Result<(), Error> {
        if self.operations.len() == MAX_OPERATIONS {
            return Err(fail("too many symmetry operations"));
        }
        self.operations.push(Operation::parse(s).map_err(fail)?);
        Ok(())
    }

    fn validate_header(&mut self, cols: &[Option<Field>]) -> Result<(), Error> {
        let mut seen = HashSet::new();
        for col in cols.iter().flatten() {
            if !seen.insert(*col) {
                return Err(fail("duplicate CIF loop field"));
            }
        }
        if seen.iter().any(|x| x.is_site()) {
            if self.saw_site_loop || ![Label, Element, X, Y, Z].iter().all(|f| seen.contains(f)) {
                return Err(fail("expected one atom-site loop with label, element, and three fractional coordinates"));
            }
            if seen.iter().any(|x| !x.is_site()) {
                return Err(fail("mixed categories in the atom-site loop"));
            }
            self.saw_site_loop = true;
        } else if seen.iter().any(|f| *f != Operation) {
            return Err(fail("unexpected crystal scalar in a loop"));
        }
        Ok(())
    }

    fn push_row(&mut self, mut row: BTreeMap<Field, String>) -> Result<(), Error> {
        if let Some(op) = row.remove(&Operation) {
            return self.add_operator(&op);
        }
        if row.is_empty() {
            return Ok(());
        }
        if self.sites.len() == MAX_SITES {
            return Err(fail("too many CIF source sites"));
        }
        let mut get = |f| {
            row.remove(&f)
                .ok_or_else(|| fail("missing required atom-site value"))
        };
        let label = get(Label)?;
        if label.is_empty() || label.len() > 128 {
            return Err(fail("invalid atom-site label"));
        }
        let symbol = get(Element)?;
        let element = type_element(&symbol).ok_or_else(|| fail("unsupported CIF type symbol"))?;
        let fractional = DVec3::new(number(&get(X)?)?, number(&get(Y)?)?, number(&get(Z)?)?);
        if fractional.abs().max_element() > 1e6 {
            return Err(fail("fractional coordinate out of range"));
        }
        let declared_multiplicity = row
            .remove(&Multiplicity)
            .map(|n| {
                n.parse::<u16>()
                    .ok()
                    .filter(|x| (1..=MAX_OPERATIONS as u16).contains(x))
                    .ok_or_else(|| fail("invalid atom-site multiplicity"))
            })
            .transpose()?;
        let raw = row.remove(&Occupancy);
        let occupancy = raw.as_ref().map(|x| number(x)).transpose()?.unwrap_or(1.0);
        if !(0.0..=1.0).contains(&occupancy) {
            return Err(fail("occupancy must be between 0 and 1"));
        }
        self.sites.push(Site {
            label,
            element,
            type_symbol: symbol,
            declared_multiplicity,
            fractional,
            occupancy,
            occupancy_explicit: raw.is_some(),
            disorder_assembly: row.remove(&Assembly),
            disorder_group: row.remove(&Disorder),
        });
        Ok(())
    }

    fn finish_loop(&mut self) -> Result<(), Error> {
        if let Some(l) = self.loop_.take() {
            if !l.reading_rows || l.at != 0 {
                return Err(fail("empty or incomplete CIF loop"));
            }
        }
        Ok(())
    }

    fn token(&mut self, token: Token<'_>) -> Result<(), Error> {
        let bare = match token {
            Token::Bare(s) => s,
            _ => "",
        };
        let tag = bare.starts_with('_');
        let loop_start = bare.eq_ignore_ascii_case("loop_");
        let data = bare
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("data_"));
        if bare.eq_ignore_ascii_case("stop_")
            || bare.eq_ignore_ascii_case("global_")
            || bare
                .get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("save_"))
        {
            return Err(fail("unsupported CIF save frame or reserved directive"));
        }
        if let Some(field) = self.pending.take() {
            if tag || data || loop_start {
                return Err(fail("missing scalar CIF value"));
            }
            if let Some(field) = field {
                let s = value(token)
                    .ok_or_else(|| fail("required crystal scalar is not a short known value"))?;
                if field == Operation {
                    return self.add_operator(s);
                }
                if field.is_site() {
                    return Err(fail("atom sites must be in a CIF loop"));
                }
                if let Some(previous) = self.scalars.get(&field) {
                    // Modern and legacy CIF spellings often occur together.
                    if !matches!(field, Group | Number) || previous != s {
                        return Err(fail("duplicate or conflicting crystal field"));
                    }
                } else {
                    self.scalars.insert(field, s.to_owned());
                }
            }
            return Ok(());
        }
        // Retain the presence of unhandled file topology. Its omission from
        // the preview must not be permission to substitute inferred bonds.
        if tag
            && (bare
                .get(..11)
                .is_some_and(|p| p.eq_ignore_ascii_case("_geom_bond_"))
                || bare
                    .get(..11)
                    .is_some_and(|p| p.eq_ignore_ascii_case("_geom_bond.")))
        {
            self.has_declared_bond_geometry = true;
        }
        if let Some(mut l) = self.loop_.take() {
            if tag && !l.reading_rows {
                if l.cols.len() == MAX_COLUMNS {
                    return Err(fail("too many CIF loop columns"));
                }
                l.cols.push(Field::get(bare));
                self.loop_ = Some(l);
                return Ok(());
            }
            if tag || data || loop_start {
                self.loop_ = Some(l);
                self.finish_loop()?;
            } else {
                if !l.reading_rows {
                    if l.cols.is_empty() {
                        return Err(fail("CIF loop has no columns"));
                    }
                    self.validate_header(&l.cols)?;
                    l.reading_rows = true;
                }
                if let Some(f) = l.cols[l.at] {
                    match value(token) {
                        Some(s) => {
                            l.row.insert(f, s.to_owned());
                        }
                        None if matches!(f, Assembly | Disorder)
                            && matches!(token, Token::Bare(".")) => {}
                        None => {
                            return Err(fail(
                                "unknown, inapplicable, or multiline required loop value",
                            ))
                        }
                    }
                }
                l.at += 1;
                if l.at == l.cols.len() {
                    self.push_row(std::mem::take(&mut l.row))?;
                    l.at = 0;
                }
                self.loop_ = Some(l);
                return Ok(());
            }
        }
        if data {
            let name = &bare[5..];
            if self.name.is_some() || name.is_empty() || name.len() > 128 {
                return Err(fail("expected one named CIF data block"));
            }
            self.name = Some(name.to_owned());
        } else if self.name.is_none() {
            return Err(fail("missing CIF data block"));
        } else if tag {
            self.pending = Some(Field::get(bare));
        } else if loop_start {
            self.loop_ = Some(Loop::default());
        } else {
            return Err(fail("unexpected free CIF value"));
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Crystal, Error> {
        self.finish_loop()?;
        if self.pending.is_some() || self.sites.is_empty() {
            return Err(fail("incomplete CIF crystal"));
        }
        let labels: HashSet<_> = self.sites.iter().map(|s| s.label.as_str()).collect();
        if labels.len() != self.sites.len() {
            return Err(fail("duplicate CIF atom-site label"));
        }
        let cell = cell(&self.scalars)?;
        let declared_group = self.scalars.remove(&Group);
        let declared_number = self
            .scalars
            .remove(&Number)
            .map(|s| {
                s.parse::<u16>()
                    .ok()
                    .filter(|v| (1..=230).contains(v))
                    .ok_or_else(|| fail("invalid space-group number"))
            })
            .transpose()?;
        let file_operations = !self.operations.is_empty();
        if !file_operations {
            let p1 = declared_group.as_deref().is_some_and(|s| {
                s.split_ascii_whitespace()
                    .collect::<String>()
                    .eq_ignore_ascii_case("p1")
            });
            if (p1 && declared_number.is_none_or(|n| n == 1))
                || (declared_group.is_none() && declared_number == Some(1))
            {
                self.operations.push(Operation::IDENTITY);
            } else {
                return Err(fail(
                    "missing explicit symmetry operations; only declared P 1 may omit the loop",
                ));
            }
        }
        symmetry::validate(
            &self.operations,
            cell,
            declared_group.as_deref(),
            declared_number,
        )
        .map_err(fail)?;
        self.sites
            .len()
            .checked_mul(self.operations.len())
            .filter(|n| *n <= MAX_IMAGE_TRIALS)
            .ok_or_else(|| fail("CIF symmetry expansion exceeds preview budget"))?;
        let mut images = Vec::<Image>::new();
        let mut rounded_special_positions = false;
        for (i, site) in self.sites.iter().enumerate() {
            let start = images.len();
            let add = |images: &mut Vec<Image>, tolerance: f64| {
                for (j, op) in self.operations.iter().enumerate() {
                    let fractional = DVec3::from_array(
                        op.apply(site.fractional)
                            .to_array()
                            .map(|x| x.rem_euclid(1.0)),
                    );
                    // Deduplicate only within one source site.
                    if images[start..].iter().any(|v| {
                        let d = (v.fractional - fractional).abs();
                        d.min(DVec3::ONE - d).max_element() <= tolerance
                    }) {
                        continue;
                    }
                    images.push(Image {
                        source_site: i as u32,
                        operation: j as u16,
                        fractional,
                    });
                }
            };
            add(&mut images, 1e-8);
            if let Some(expected) = site.declared_multiplicity.map(usize::from) {
                if images.len() - start > expected {
                    // Certain published CIFs round exact special coordinates (e.g. 0.3333).
                    // Only use the wider tolerance if the file declares multiplicity;
                    // retain original numerical coordinates and report the approximation.
                    images.truncate(start);
                    add(&mut images, 1e-4);
                    rounded_special_positions = true;
                }
                if images.len() - start != expected {
                    return Err(fail("expanded site contradicts the declared multiplicity"));
                }
            }
        }
        Ok(Crystal {
            name: self.name.ok_or_else(|| fail("missing CIF block"))?,
            cell,
            declared_group,
            declared_number,
            file_operations,
            rounded_special_positions,
            has_declared_bond_geometry: self.has_declared_bond_geometry,
            operations: self.operations,
            sites: self.sites,
            images,
        })
    }
}

fn cell(values: &BTreeMap<Field, String>) -> Result<[DVec3; 3], Error> {
    let n = |f| {
        number(
            values
                .get(&f)
                .ok_or_else(|| fail("missing CIF cell parameter"))?,
        )
    };
    basis_from_parameters([n(A)?, n(B)?, n(C)?], [n(Alpha)?, n(Beta)?, n(Gamma)?])
}

fn basis_from_parameters(lengths: [f64; 3], angles: [f64; 3]) -> Result<[DVec3; 3], Error> {
    if lengths.iter().any(|&v| !(1e-6..=1e8).contains(&v))
        || angles.iter().any(|&v| !(1e-4..=179.9999).contains(&v))
    {
        return Err(fail("invalid CIF cell lengths or angles"));
    }
    let [a, b, c] = lengths;
    let [ca, cb, cg] = angles.map(|x| x.to_radians().cos());
    let sg = angles[2].to_radians().sin();
    let y = (ca - cb * cg) / sg;
    let z2 = 1. - cb * cb - y * y;
    if z2 <= 1e-12 {
        return Err(fail("degenerate CIF cell"));
    }
    Ok([
        DVec3::new(a, 0., 0.),
        DVec3::new(b * cg, b * sg, 0.),
        DVec3::new(c * cb, c * y, c * z2.sqrt()),
    ])
}

/// No structure is returned until successful EOF and scientific validation.
#[derive(Default)]
pub struct Parser {
    lexer: Lexer,
    collecting: Collector,
    bytes: usize,
    failed: bool,
}
impl Parser {
    pub fn push(&mut self, chunk: &[u8]) -> Result<(), Error> {
        if self.failed {
            return Err(fail("CIF parsing already failed"));
        }
        let counted = self
            .bytes
            .checked_add(chunk.len())
            .filter(|&n| n <= MAX_FILE_BYTES);
        let Some(n) = counted else {
            self.failed = true;
            return Err(fail("CIF exceeds 32 MiB preview limit"));
        };
        self.bytes = n;
        let collector = &mut self.collecting;
        let r = self.lexer.push(chunk, &mut |at: u64, t: Token<'_>| {
            collector.token(t).map_err(|e| Error {
                byte: Some(at),
                ..e
            })
        });
        self.failed = r.is_err();
        r
    }

    pub fn finish(mut self) -> Result<Crystal, Error> {
        if self.failed {
            return Err(fail("CIF parsing already failed"));
        }
        self.lexer.finish(&mut |at: u64, t: Token<'_>| {
            self.collecting.token(t).map_err(|e| Error {
                byte: Some(at),
                ..e
            })
        })?;
        self.collecting.finish()
    }
}
