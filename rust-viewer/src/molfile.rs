//! Explicit first-record MOL/SDF CTAB viewer subset.
//!
//! Fixed-width fields and identifiers follow [BIOVIA Chemistry 2026 CTfile
//! Formats](https://www.3ds.com/assets/invest/2026-01/biovia_chemistry_2026_ctfile_formats.pdf),
//! chapters 6, 7 and 10 (V2000 counts, atom/bond blocks, properties and SDfiles).
//! The source's 1-based atom indices become 0-based without reordering. The
//! explicit type is kept: 1 single, 2 double, 3 triple, 4 aromatic as used by
//! CTAB producers. This is not a stereochemistry, isotope, S-group or SDF data
//! parser; it does not assign missing bonds or read subsequent SDF records.

use crate::{bonds::BondAtom, structure::Element};
use glam::DVec3;
use std::{collections::HashSet, fmt, ops::Range};

const MAX_RECORD_BYTES: usize = 1024 * 1024;
const MAX_LINE_BYTES: usize = 8192;
const MAX_ATOMS: usize = 999;
const MAX_BONDS: usize = 999;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExplicitBond {
    /// Zero-based indices into the original atom-block order.
    pub a: u32,
    pub b: u32,
    pub order: u8,
}

#[derive(Debug)]
pub struct Molfile {
    pub atoms: Vec<BondAtom>,
    pub bonds: Vec<ExplicitBond>,
    pub formal_charges: Vec<i8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MolfileError {
    pub line: usize,
    pub reason: &'static str,
}
impl fmt::Display for MolfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MOL/SDF 第 {} 行：{}", self.line, self.reason)
    }
}
impl std::error::Error for MolfileError {}

struct Reader<'a> {
    lines: std::str::Lines<'a>,
    number: usize,
    size: usize,
}
impl<'a> Reader<'a> {
    fn error(&self, reason: &'static str) -> MolfileError {
        MolfileError {
            line: self.number,
            reason,
        }
    }

    fn line(&mut self, missing: &'static str) -> Result<&'a str, MolfileError> {
        self.number += 1;
        let line = self.lines.next().ok_or_else(|| self.error(missing))?;
        // Count both CRLF bytes conservatively without copying either.
        self.size = self.size.saturating_add(line.len().saturating_add(2));
        if line.len() > MAX_LINE_BYTES || self.size > MAX_RECORD_BYTES {
            return Err(self.error("第一条记录或单行超出大小限制"));
        }
        Ok(line)
    }

    fn ascii(&mut self, missing: &'static str) -> Result<&'a str, MolfileError> {
        let line = self.line(missing)?;
        if !line.bytes().all(|b| b.is_ascii_graphic() || b == b' ') {
            return Err(self.error("连接表定宽字段必须由 ASCII 字符组成"));
        }
        Ok(line)
    }

    fn field(
        &self,
        line: &'a str,
        at: Range<usize>,
        missing: &'static str,
    ) -> Result<&'a str, MolfileError> {
        line.get(at)
            .map(str::trim)
            .ok_or_else(|| self.error(missing))
    }

    fn unsigned(&self, field: Option<&str>, invalid: &'static str) -> Result<usize, MolfileError> {
        field
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| self.error(invalid))
    }

    fn atom_index(&self, text: Option<&str>, count: usize) -> Result<usize, MolfileError> {
        let invalid = "键端点或属性引用了不存在的原子";
        let index = self.unsigned(text, invalid)?;
        if !(1..=count).contains(&index) {
            return Err(self.error(invalid));
        }
        Ok(index - 1)
    }
}

/// Reads the first complete stamped V2000 connection table in a MOL or SDF
/// string, or returns the source line of a malformed/unsupported record.
pub fn parse_v2000(text: &str) -> Result<Molfile, MolfileError> {
    let mut r = Reader {
        lines: text.lines(),
        number: 0,
        size: 0,
    };
    for _ in 0..3 {
        r.line("缺少三行 MOL 文件头")?;
    }
    let counts = r.ascii("缺少 V2000 计数行")?;
    if counts.split_ascii_whitespace().last() == Some("V3000") {
        return Err(r.error("不支持 V3000，仅支持 V2000"));
    }
    if r.field(counts, 33..39, "缺少定宽 V2000 版本字段")? != "V2000"
        || !counts.get(39..).is_some_and(|tail| tail.trim().is_empty())
    {
        return Err(r.error("不支持的 CTAB 版本"));
    }
    let na_field = r.field(counts, 0..3, "缺少原子数")?;
    let nb_field = r.field(counts, 3..6, "缺少键数")?;
    let na = r.unsigned(Some(na_field), "原子数无效")?;
    let nb = r.unsigned(Some(nb_field), "键数无效")?;
    if na == 0 || na > MAX_ATOMS || nb > MAX_BONDS || nb > na * (na - 1) / 2 {
        return Err(r.error("原子/键数超出本格式或图的有效范围"));
    }
    if !r
        .field(counts, 6..9, "缺少原子列表计数")?
        .chars()
        .all(|c| c == '0')
    {
        return Err(r.error("不支持查询原子列表"));
    }

    let mut mol = Molfile {
        atoms: Vec::with_capacity(na),
        bonds: Vec::with_capacity(nb),
        formal_charges: Vec::with_capacity(na),
    };
    for _ in 0..na {
        let atom = r.ascii("原子块提前结束")?;
        let read_coord = |at| {
            r.field(atom, at, "原子坐标字段不足")?
                .parse::<f64>()
                .ok()
                .filter(|x| x.is_finite() && x.abs() <= 1.0e12)
                .ok_or_else(|| r.error("原子坐标无效或超出范围"))
        };
        let point = DVec3::new(read_coord(0..10)?, read_coord(10..20)?, read_coord(20..30)?);
        if atom.as_bytes().get(30) != Some(&b' ') {
            return Err(r.error("坐标与元素字段之间缺少空格"));
        }
        let element = Element::parse(r.field(atom, 31..34, "缺少元素符号")?)
            .ok_or_else(|| r.error("未知元素或不支持的查询/占位原子"))?;
        let charge = match r.field(atom, 36..39, "缺少原子电荷字段")? {
            "" | "0" | "4" => 0, // 4 denotes an uncharged doublet radical.
            "1" => 3,
            "2" => 2,
            "3" => 1,
            "5" => -1,
            "6" => -2,
            "7" => -3,
            _ => return Err(r.error("原子块电荷代码无效")),
        };
        mol.atoms.push(BondAtom { point, element });
        mol.formal_charges.push(charge);
    }

    let mut seen_bonds = HashSet::with_capacity(nb);
    for _ in 0..nb {
        let bond = r.ascii("键块提前结束")?;
        let a = r.atom_index(Some(r.field(bond, 0..3, "缺少键起点")?), na)? as u32;
        let b = r.atom_index(Some(r.field(bond, 3..6, "缺少键终点")?), na)? as u32;
        let order = r.unsigned(Some(r.field(bond, 6..9, "缺少键级")?), "键级无效")?;
        if !(1..=4).contains(&order) {
            return Err(r.error("不支持的键类型，仅接受单、双、三键与芳香键"));
        }
        if a == b || !seen_bonds.insert((a.min(b), a.max(b))) {
            return Err(r.error("不能包含自连键或重复键"));
        }
        mol.bonds.push(ExplicitBond {
            a,
            b,
            order: order as u8,
        });
    }

    let mut override_legacy_charges = false;
    let mut seen_charge = vec![false; na];
    let mut seen_radical = vec![false; na];
    loop {
        let line = r.line("第一条记录缺少 M  END")?;
        let stripped = line.trim_end_matches(' ');
        if stripped == "M  END" {
            return Ok(mol);
        }
        if line.starts_with("M  CHG") || line.starts_with("M  RAD") {
            let radical = line.starts_with("M  RAD");
            if !override_legacy_charges {
                mol.formal_charges.fill(0);
                override_legacy_charges = true;
            }
            let mut cols = line[6..].split_ascii_whitespace();
            let n = r.unsigned(cols.next(), "电荷或自由基属性计数无效")?;
            if !(1..=8).contains(&n) {
                return Err(r.error("电荷或自由基属性每行应包含 1 至 8 项"));
            }
            for _ in 0..n {
                let index = r.atom_index(cols.next(), na)?;
                let value = cols
                    .next()
                    .and_then(|s| s.parse::<i8>().ok())
                    .ok_or_else(|| r.error("电荷或自由基属性项不完整"))?;
                if radical {
                    if !(0..=3).contains(&value)
                        || std::mem::replace(&mut seen_radical[index], true)
                    {
                        return Err(r.error("自由基属性超出范围或重复"));
                    }
                } else {
                    if !(-15..=15).contains(&value)
                        || std::mem::replace(&mut seen_charge[index], true)
                    {
                        return Err(r.error("形式电荷超出范围或重复"));
                    }
                    mol.formal_charges[index] = value;
                }
            }
            if cols.next().is_some() {
                return Err(r.error("电荷或自由基属性项超过声明数量"));
            }
        } else if line.starts_with("A  ") || line.starts_with("G  ") {
            // Alias / group abbreviation display text follows the property line.
            // Consume it as text so that even a literal M  END label is not EOF.
            r.line("缺少原子别名或分组标签")?;
        } else if line.starts_with("S  SKP") {
            let count = r.unsigned(line.get(6..).map(str::trim), "跳过属性计数无效")?;
            for _ in 0..count {
                r.line("跳过的属性行提前结束")?;
            }
        } else if line.starts_with("M  V30") || line.starts_with("M  ALS") {
            return Err(r.error("不支持 V3000 或查询原子列表"));
        } else if !(line.starts_with("M  ") || line.starts_with("V  ") || stripped.is_empty()) {
            // Prevent undeclared geometry rows or a next SDF record from being
            // accepted as ignored properties of the first connection table.
            return Err(r.error("连接表属性无效或计数与实际行数不符"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(x: f64, symbol: &str, charge: u8) -> String {
        format!(
            "{x:10.4}{:10.4}{:10.4} {symbol:<3} 0{charge:3}  0  0  0  0  0  0  0  0  0  0\n",
            0.0, -0.125
        )
    }

    fn fixture(atom_rows: &[(&str, u8)], bonds: &[(usize, usize, usize)], props: &str) -> String {
        let mut out = format!(
            "测试分子\n  dot               3D\n\n{:3}{:3}  0  0  0  0            999 V2000\n",
            atom_rows.len(),
            bonds.len()
        );
        for (i, &(element, charge)) in atom_rows.iter().enumerate() {
            out.push_str(&atom(i as f64 * 1.2 - 2.0, element, charge));
        }
        for &(a, b, order) in bonds {
            out.push_str(&format!("{a:3}{b:3}{order:3}  0  0  0  0\n"));
        }
        out.push_str(props);
        out
    }

    #[test]
    fn reads_only_first_sdf_and_preserves_all_supported_orders_and_atom_order() {
        let text = fixture(
            &[("C", 0), ("O", 0), ("Cl", 0), ("C", 0), ("N", 0)],
            &[(2, 1, 2), (1, 3, 1), (4, 5, 3), (3, 5, 4)],
            "M  END\n>  <FIT>\nignored\n\n$$$$\nnot a valid next record\n",
        )
        .replace('\n', "\r\n");
        let model = parse_v2000(&text).unwrap();
        assert_eq!(model.atoms.len(), 5);
        assert_eq!(model.atoms[2].element.symbol(), "Cl");
        assert_eq!(model.atoms[0].point, DVec3::new(-2.0, 0.0, -0.125));
        assert_eq!(
            model.bonds,
            [
                ExplicitBond {
                    a: 1,
                    b: 0,
                    order: 2
                },
                ExplicitBond {
                    a: 0,
                    b: 2,
                    order: 1
                },
                ExplicitBond {
                    a: 3,
                    b: 4,
                    order: 3
                },
                ExplicitBond {
                    a: 2,
                    b: 4,
                    order: 4
                },
            ]
        );
    }

    #[test]
    fn explicit_zero_bonds_stays_empty_even_with_near_atoms() {
        let model = parse_v2000(&fixture(&[("C", 0), ("O", 0)], &[], "M  END")).unwrap();
        assert!(model.bonds.is_empty());
    }

    #[test]
    fn m_chg_and_m_rad_supersede_the_legacy_columns() {
        let atoms = [("N", 3), ("O", 5), ("H", 0), ("Na", 2)];
        let model = parse_v2000(&fixture(&atoms, &[], "M  END")).unwrap();
        assert_eq!(model.formal_charges, [1, -1, 0, 2]);
        let model = parse_v2000(&fixture(
            &atoms,
            &[],
            "M  RAD  1   3   2\nM  CHG  1   1   1\nM  CHG  1   2  -2\nM  END",
        ))
        .unwrap();
        assert_eq!(model.formal_charges, [1, -2, 0, 0]);
        let model = parse_v2000(&fixture(&atoms, &[], "M  RAD  1   3   2\nM  END")).unwrap();
        assert_eq!(model.formal_charges, [0, 0, 0, 0]);
    }

    #[test]
    fn rejects_wrong_version_duplicate_missing_out_of_range_and_query_bonds() {
        let atoms = [("C", 0), ("O", 0), ("H", 0)];
        for bonds in [
            vec![(1, 1, 1)],
            vec![(1, 4, 1)],
            vec![(0, 1, 2)],
            vec![(1, 2, 5)],
            vec![(1, 2, 1), (2, 1, 2)],
        ] {
            assert!(parse_v2000(&fixture(&atoms, &bonds, "M  END")).is_err());
        }
        let ok = fixture(&atoms, &[(1, 2, 2)], "M  END");
        assert!(parse_v2000(&ok.replace("V2000", "V3000")).is_err());
        assert!(parse_v2000(&ok.replace("M  END", "$$$$")).is_err());
        assert!(parse_v2000(&ok.replace(" -2.0000", "      NaN")).is_err());
        assert!(parse_v2000(&fixture(&[("R#", 0)], &[], "M  END")).is_err());
        assert!(parse_v2000(&fixture(&atoms, &[], "  1  2  2  0\nM  END")).is_err());
        assert!(parse_v2000(&fixture(&atoms, &[], "M  CHG  1   1  16\nM  END")).is_err());
        assert!(parse_v2000(&fixture(
            &atoms,
            &[],
            "M  CHG  1   1  -1\nM  CHG  1   1   2\nM  END"
        ))
        .is_err());
    }
}
