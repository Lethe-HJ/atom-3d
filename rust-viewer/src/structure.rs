use glam::DVec3;
use serde::Deserialize;
use std::fmt;

pub const MAX_XYZ_ATOMS: usize = 100_000;
pub const MAX_FILE_BYTES: u32 = 24 * 1024 * 1024;
const ELEMENTS: [&str; 118] = [
    "H", "He", "Li", "Be", "B", "C", "N", "O", "F", "Ne", "Na", "Mg", "Al", "Si", "P", "S", "Cl",
    "Ar", "K", "Ca", "Sc", "Ti", "V", "Cr", "Mn", "Fe", "Co", "Ni", "Cu", "Zn", "Ga", "Ge", "As",
    "Se", "Br", "Kr", "Rb", "Sr", "Y", "Zr", "Nb", "Mo", "Tc", "Ru", "Rh", "Pd", "Ag", "Cd", "In",
    "Sn", "Sb", "Te", "I", "Xe", "Cs", "Ba", "La", "Ce", "Pr", "Nd", "Pm", "Sm", "Eu", "Gd", "Tb",
    "Dy", "Ho", "Er", "Tm", "Yb", "Lu", "Hf", "Ta", "W", "Re", "Os", "Ir", "Pt", "Au", "Hg", "Tl",
    "Pb", "Bi", "Po", "At", "Rn", "Fr", "Ra", "Ac", "Th", "Pa", "U", "Np", "Pu", "Am", "Cm", "Bk",
    "Cf", "Es", "Fm", "Md", "No", "Lr", "Rf", "Db", "Sg", "Bh", "Hs", "Mt", "Ds", "Rg", "Cn", "Nh",
    "Fl", "Mc", "Lv", "Ts", "Og",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Element(u8);

impl Element {
    pub(crate) fn parse(symbol: &str) -> Option<Self> {
        ELEMENTS
            .iter()
            .position(|&s| s == symbol)
            .map(|i| Self(i as u8))
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn index(self) -> u8 {
        self.0
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn from_index(index: u8) -> Option<Self> {
        (usize::from(index) < ELEMENTS.len()).then_some(Self(index))
    }

    pub fn symbol(self) -> &'static str {
        ELEMENTS[self.0 as usize]
    }

    pub fn rgb(self) -> [u8; 3] {
        match self.symbol() {
            "H" => [220, 230, 240],
            "C" => [133, 157, 177],
            "N" => [89, 149, 254],
            "O" => [245, 91, 97],
            "P" => [245, 170, 72],
            "Li" => [184, 133, 253],
            "Fe" => [232, 128, 74],
            "F" | "Cl" => [99, 217, 146],
            "S" => [234, 213, 95],
            _ => [97, 198, 209],
        }
    }
}

#[derive(Debug, Clone)]
pub struct Structure {
    positions: Vec<DVec3>,
    elements: Vec<Element>,
    pub cell: Option<[DVec3; 3]>,
    oxidation_states: Option<Vec<Option<f64>>>,
}

impl Structure {
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn from_sample(positions: Vec<DVec3>, elements: Vec<Element>) -> Self {
        debug_assert_eq!(positions.len(), elements.len());
        Self {
            positions,
            elements,
            cell: None,
            oxidation_states: None,
        }
    }

    pub fn len(&self) -> usize {
        self.positions.len()
    }
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }
    pub fn positions(&self) -> &[DVec3] {
        &self.positions
    }
    pub fn oxidation_states(&self) -> Option<&[Option<f64>]> {
        self.oxidation_states.as_deref()
    }
    pub fn elements(&self) -> &[Element] {
        &self.elements
    }
}

#[derive(Debug)]
pub struct ParseError(String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ParseError {}

fn error(message: impl Into<String>) -> ParseError {
    ParseError(message.into())
}

fn position(values: [f64; 3]) -> Option<DVec3> {
    values
        .iter()
        .all(|n| n.is_finite() && n.abs() <= 1.0e12)
        .then(|| DVec3::from_array(values))
}

pub fn parse_xyz(text: &str) -> Result<Structure, ParseError> {
    let mut lines = text.lines();
    let count = lines
        .next()
        .and_then(|s| {
            s.trim_start_matches('\u{feff}')
                .trim()
                .parse::<usize>()
                .ok()
        })
        .ok_or_else(|| error("XYZ 第 1 行应为原子数。"))?;
    if !(1..=MAX_XYZ_ATOMS).contains(&count) {
        return Err(error(format!(
            "R0 支持 1 到 {MAX_XYZ_ATOMS} 个原子的单帧 XYZ。"
        )));
    }
    let comment = lines.next().ok_or_else(|| error("XYZ 缺少第 2 行注释。"))?;
    if comment.contains("Properties=") || comment.contains("Lattice=") {
        return Err(error("R0 仅支持基础 XYZ，暂不支持 ExtXYZ 元数据。"));
    }
    let mut structure = Structure {
        positions: Vec::with_capacity(count),
        elements: Vec::with_capacity(count),
        cell: None,
        oxidation_states: None,
    };
    for i in 0..count {
        let line_no = i + 3;
        let bad_row = || error(format!("XYZ 第 {line_no} 行应为元素符号和三个有效坐标。"));
        let mut row = lines
            .next()
            .ok_or_else(|| error(format!("XYZ 在第 {line_no} 行前结束，少于声明的原子数。")))?
            .split_ascii_whitespace();
        let element = row.next().and_then(Element::parse).ok_or_else(bad_row)?;
        let mut values = [0.0; 3];
        for value in &mut values {
            *value = row
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(bad_row)?;
        }
        if row.next().is_some() {
            return Err(bad_row());
        }
        structure
            .positions
            .push(position(values).ok_or_else(bad_row)?);
        structure.elements.push(element);
    }
    if lines.any(|s| !s.trim().is_empty()) {
        return Err(error("XYZ 包含额外原子行或更多帧；R0 只支持单帧。"));
    }
    Ok(structure)
}

#[derive(Deserialize)]
struct CrystalJson {
    lattice: LatticeJson,
    sites: Vec<SiteJson>,
}
#[derive(Deserialize)]
struct LatticeJson {
    matrix: [[f64; 3]; 3],
}
#[derive(Deserialize)]
struct SiteJson {
    xyz: [f64; 3],
    species: Vec<SpeciesJson>,
}
#[derive(Deserialize)]
struct SpeciesJson {
    element: String,
    occu: f64,
    oxidation_state: Option<f64>,
}

pub fn parse_crystal_json(text: &str) -> Result<Structure, ParseError> {
    let data: CrystalJson =
        serde_json::from_str(text).map_err(|e| error(format!("晶体 JSON：{e}")))?;
    if !(1..=MAX_XYZ_ATOMS).contains(&data.sites.len()) {
        return Err(error("晶体 JSON 原子数超出 R0 范围。"));
    }
    let [a, b, c] = data.lattice.matrix.map(position);
    let basis = [a, b, c].map(|v| v.unwrap_or(DVec3::ZERO));
    let [a, b, c] = basis;
    if a.dot(b.cross(c)).abs() <= 1.0e-12 {
        return Err(error("晶胞矩阵无效。"));
    }
    let mut structure = Structure {
        positions: Vec::with_capacity(data.sites.len()),
        elements: Vec::with_capacity(data.sites.len()),
        cell: Some(basis),
        oxidation_states: Some(Vec::with_capacity(data.sites.len())),
    };
    for (i, site) in data.sites.into_iter().enumerate() {
        let [species] = site.species.as_slice() else {
            return Err(error(format!("位点 {} 不是完全占据的单元素位点。", i + 1)));
        };
        if (species.occu - 1.0).abs() > 1.0e-8 {
            return Err(error(format!("位点 {} 为部分占据，R0 不支持。", i + 1)));
        }
        structure
            .oxidation_states
            .as_mut()
            .expect("JSON states")
            .push(species.oxidation_state.filter(|v| v.is_finite()));
        structure.elements.push(
            Element::parse(&species.element)
                .ok_or_else(|| error(format!("位点 {} 的元素符号无效。", i + 1)))?,
        );
        structure
            .positions
            .push(position(site.xyz).ok_or_else(|| error(format!("位点 {} 的坐标无效。", i + 1)))?);
    }
    if structure
        .oxidation_states
        .as_ref()
        .is_some_and(|v| v.iter().all(Option::is_none))
    {
        structure.oxidation_states = None;
    }
    Ok(structure)
}

// Internal R0 transport format: little-endian x/y/z (f64) plus one atomic-number index.
const RECORD_BYTES: usize = 25;

pub fn encode_worker_atoms(structure: &Structure) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(structure.len() * RECORD_BYTES);
    for (position, element) in structure.positions().iter().zip(structure.elements()) {
        for component in position.to_array() {
            bytes.extend(component.to_le_bytes());
        }
        bytes.push(element.0);
    }
    bytes
}

pub fn decode_worker_atoms(bytes: &[u8]) -> Result<Structure, ParseError> {
    if bytes.is_empty()
        || bytes.len() % RECORD_BYTES != 0
        || bytes.len() / RECORD_BYTES > MAX_XYZ_ATOMS
    {
        return Err(error("Worker 返回了无效的结构缓冲。"));
    }
    let count = bytes.len() / RECORD_BYTES;
    let mut s = Structure {
        positions: Vec::with_capacity(count),
        elements: Vec::with_capacity(count),
        cell: None,
        oxidation_states: None,
    };
    for row in bytes.chunks_exact(RECORD_BYTES) {
        let values = std::array::from_fn(|i| {
            let mut item = [0; 8];
            item.copy_from_slice(&row[i * 8..i * 8 + 8]);
            f64::from_le_bytes(item)
        });
        let element = row[24];
        if usize::from(element) >= ELEMENTS.len() {
            return Err(error("Worker 返回了无效的元素。"));
        }
        s.positions
            .push(position(values).ok_or_else(|| error("Worker 返回了无效的坐标。"))?);
        s.elements.push(Element(element));
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_single_frame_without_altering_coordinates() {
        let s = parse_xyz("\u{feff}2\r\nexample\r\nO -1.25 0 2e-2\r\nH 1 0 0\r\n").unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s.elements()[0].symbol(), "O");
        assert_eq!(s.positions()[0], DVec3::new(-1.25, 0.0, 0.02));
    }

    #[test]
    fn rejects_unsupported_or_invalid_input() {
        for input in [
            "",
            "0\n\n",
            "100001\n\n",
            "2\n\nO 0 0 0",
            "1\n\nXx 0 0 0",
            "1\n\nO NaN 0 0",
            "1\n\nO 0 0 0 3",
            "1\n\nO 0 0 0\n1\n\nO 1 0 0",
            "1\nProperties=species:S:1:pos:R:3\nO 0 0 0",
        ] {
            assert!(parse_xyz(input).is_err(), "{input:?}");
        }
    }

    #[test]
    fn worker_records_round_trip_without_losing_coordinates() {
        let s = parse_xyz("2\n\nH -1.123456789 0 0\nOg 1 0.1 0\n").unwrap();
        let bytes = encode_worker_atoms(&s);
        let copy = decode_worker_atoms(&bytes).unwrap();
        assert_eq!(s.positions(), copy.positions());
        assert_eq!(s.elements(), copy.elements());
        assert!(decode_worker_atoms(&bytes[..bytes.len() - 1]).is_err());
        let mut broken = bytes;
        broken[24] = 255;
        assert!(decode_worker_atoms(&broken).is_err());
    }

    #[test]
    fn reads_existing_lifepo4_fixture() {
        let s = parse_crystal_json(include_str!("../../public/structures/LiFePO4.json")).unwrap();
        assert_eq!(s.len(), 28);
        assert_eq!(s.positions()[0], DVec3::ZERO);
        assert_eq!(s.cell.unwrap()[0].x, 4.654917190000101);
        let composition = |wanted| s.elements().iter().filter(|e| e.symbol() == wanted).count();
        assert_eq!(
            [
                composition("Li"),
                composition("Fe"),
                composition("P"),
                composition("O")
            ],
            [4, 4, 4, 16]
        );
    }
}
