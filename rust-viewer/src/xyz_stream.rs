//! A bounded, incremental parser for one plain XYZ frame.

use crate::{
    extxyz::{parse_extxyz_header, ExtXyzHeader, PropertyKind},
    structure::Element,
};
use glam::DVec3;
use std::{collections::HashSet, fmt};

pub const MAX_STREAM_XYZ_ATOMS: u32 = 20_000_000;
const MAX_LINE_BYTES: usize = 64 * 1024;

// At most 15 digits means the significand and the power of ten are
// exactly representable. One IEEE division gives the same correctly
// rounded value as Rust's parser; apply the sign afterwards for -0.
#[inline]
fn short_coordinate(text: &str) -> Option<f64> {
    const POW10: [f64; 16] = [
        1., 10., 100., 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15,
    ];
    let (negative, body) = match text.as_bytes() {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        body => (false, body),
    };
    if body.is_empty() || body.len() > 16 {
        return text.parse().ok();
    }
    let mut significand = 0u64;
    let mut digits = 0usize;
    let mut dot = None;
    for &byte in body {
        match byte {
            b'0'..=b'9' => {
                significand = significand * 10 + u64::from(byte - b'0');
                digits += 1;
            }
            b'.' if dot.is_none() => dot = Some(digits),
            _ => return text.parse().ok(),
        }
    }
    if !(1..=15).contains(&digits) {
        return text.parse().ok();
    }
    let value = match dot {
        Some(before) => (significand as f64) / POW10[digits - before],
        None => significand as f64,
    };
    Some(if negative { -value } else { value })
}


#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XyzStreamError {
    InvalidCount,
    CountOutOfRange,
    MissingComment,
    ExtendedXyz,
    ExtendedError { line: u32, reason: String },
    InvalidUtf8 { line: u32 },
    LineTooLong { line: u32 },
    InvalidAtom { line: u32 },
    Truncated { expected: u32, parsed: u32 },
    ExtraData { line: u32 },
    Failed,
    Finished,
}

impl fmt::Display for XyzStreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCount => f.write_str("XYZ 第 1 行应为原子数。"),
            Self::CountOutOfRange => {
                write!(f, "单帧 XYZ 支持 1 到 {MAX_STREAM_XYZ_ATOMS} 个原子。")
            }
            Self::MissingComment => f.write_str("XYZ 缺少第 2 行注释。"),
            Self::ExtendedXyz => f.write_str("请用 .extxyz 文件扩展名打开带元数据的结构。"),
            Self::ExtendedError { line, ref reason } => write!(f, "ExtXYZ 第 {line} 行：{reason}"),
            Self::InvalidUtf8 { line } => write!(f, "XYZ 第 {line} 行不是有效的 UTF-8。"),
            Self::LineTooLong { line } => write!(f, "XYZ 第 {line} 行超过 64 KiB。"),
            Self::InvalidAtom { line } => {
                write!(f, "XYZ 第 {line} 行应为元素符号和三个有效坐标。")
            }
            Self::Truncated { expected, parsed } => {
                write!(
                    f,
                    "XYZ 提前结束：声明 {expected} 个原子，只读到 {parsed} 个。"
                )
            }
            Self::ExtraData { line } => {
                write!(f, "XYZ 第 {line} 行包含额外数据；目前只支持单帧。")
            }
            Self::Failed => f.write_str("XYZ 已解析失败。"),
            Self::Finished => f.write_str("XYZ 已完成解析。"),
        }
    }
}

impl std::error::Error for XyzStreamError {}

/// Emits canonical f64 coordinates and zero-based source-row IDs in file order.
/// A feed can emit valid rows before finding an error; only a successful finish
/// marks the frame as complete.
#[derive(Default)]
pub struct XyzStream {
    carry: Vec<u8>,
    declared: Option<u32>,
    parsed: u32,
    lines: u32,
    last_element: Option<Element>,
    comment: String,
    failed: bool,
    finished: bool,
    extended: Option<Extension>,
}

#[derive(Default)]
struct Extension {
    header: Option<ExtXyzHeader>,
    id_column: Option<usize>,
    formal_charge_column: Option<usize>,
    formal_charges: Vec<i8>,
    oxidation_column: Option<usize>,
    oxidation_signs: Vec<i8>,
    ids: Vec<i64>,
    seen_ids: HashSet<i64>,
    cursor: u64,
    // Only byte spans are indexed. The browser Worker keeps the original File
    // so non-display properties are accessible without copying their values.
    row_ranges: Vec<[u32; 2]>,
}

impl Extension {
    fn set_header(&mut self, text: &str) -> Result<(), String> {
        let header = parse_extxyz_header(text).map_err(|e| e.to_string())?;
        if let Some(id) = header.property("id") {
            if id.kind != PropertyKind::Integer || id.width != 1 {
                return Err("原子 id 必须使用 id:I:1。".into());
            }
            self.id_column = Some(id.offset);
        }
        if let Some(charge) = header.property("formal_charge") {
            if charge.kind != PropertyKind::Integer || charge.width != 1 {
                return Err("形式电荷须使用 formal_charge:I:1。".into());
            }
            self.formal_charge_column = Some(charge.offset);
        }
        if let Some(oxidation) = header.property("oxidation_state") {
            if oxidation.kind != PropertyKind::Integer || oxidation.width != 1 {
                return Err("氧化态须使用 oxidation_state:I:1。".into());
            }
            self.oxidation_column = Some(oxidation.offset);
        }
        self.header = Some(header);
        Ok(())
    }

    fn parse_row(&mut self, text: &str) -> Result<(DVec3, Element), String> {
        let header = self.header.as_ref().expect("header precedes rows");
        let mut tokens = text.split_ascii_whitespace();
        let mut coords = [0.0; 3];
        let mut symbol = None;
        let mut explicit_id = None;
        let mut formal_charge = None;
        let mut oxidation_sign = None;
        for property in header.properties() {
            for column in property.columns() {
                let token = tokens.next().ok_or("原子行缺少列。")?;
                let invalid = || format!("第 {} 列不符合 {} 的类型。", column + 1, property.name);
                match property.kind {
                    PropertyKind::String => {
                        if token.contains(['"', '\'']) {
                            return Err("暂不支持带引号的逐原子字符串。".into());
                        }
                        if column == header.species_offset() {
                            symbol = Some(Element::parse(token).ok_or_else(invalid)?);
                        }
                    }
                    PropertyKind::Integer => {
                        let value: i64 = token.parse().map_err(|_| invalid())?;
                        if Some(column) == self.id_column {
                            explicit_id = Some(value);
                        }
                        if Some(column) == self.oxidation_column {
                            oxidation_sign = Some(value.signum() as i8);
                        }
                        if Some(column) == self.formal_charge_column {
                            formal_charge =
                                Some(i8::try_from(value).map_err(|_| "形式电荷超出整数范围。")?);
                        }
                    }
                    PropertyKind::Real => {
                        let value: f64 = token.parse().map_err(|_| invalid())?;
                        if !value.is_finite() {
                            return Err(invalid());
                        }
                        let p = header.position_offset();
                        if (p..p + 3).contains(&column) {
                            if value.abs() > 1.0e12 {
                                return Err(invalid());
                            }
                            coords[column - p] = value;
                        }
                    }
                    PropertyKind::Logical => {
                        if !["T", "F", "true", "false"]
                            .iter()
                            .any(|s| token.eq_ignore_ascii_case(s))
                        {
                            return Err(invalid());
                        }
                    }
                }
            }
        }
        if tokens.next().is_some() {
            return Err("原子行包含额外列。".into());
        }
        if let Some(id) = explicit_id {
            if !self.seen_ids.insert(id) {
                return Err(format!("原子 id {id} 重复。"));
            }
            self.ids.push(id);
        }
        let end = self.cursor + text.len() as u64;
        if end > u64::from(u32::MAX) {
            return Err("ExtXYZ 源文件偏移超限。".into());
        }
        if let Some(sign) = oxidation_sign {
            self.oxidation_signs.push(sign);
        }
        if let Some(charge) = formal_charge {
            self.formal_charges.push(charge);
        }
        self.row_ranges.push([self.cursor as u32, end as u32]);
        Ok((
            DVec3::from_array(coords),
            symbol.expect("validated species column"),
        ))
    }
}

impl XyzStream {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn extended() -> Self {
        Self {
            extended: Some(Extension::default()),
            ..Self::default()
        }
    }

    pub fn header(&self) -> Option<&ExtXyzHeader> {
        self.extended.as_ref()?.header.as_ref()
    }

    pub fn has_ids(&self) -> bool {
        self.extended
            .as_ref()
            .is_some_and(|x| x.id_column.is_some())
    }

    pub fn source_id(&self, row: u32) -> Option<i64> {
        self.extended.as_ref()?.ids.get(row as usize).copied()
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn formal_charges(&self) -> Option<&[i8]> {
        let extended = self.extended.as_ref()?;
        extended
            .formal_charge_column
            .map(|_| extended.formal_charges.as_slice())
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn oxidation_signs(&self) -> Option<&[i8]> {
        let extended = self.extended.as_ref()?;
        extended
            .oxidation_column
            .map(|_| extended.oxidation_signs.as_slice())
    }

    pub fn source_row_range(&self, row: u32) -> Option<[u32; 2]> {
        self.extended
            .as_ref()?
            .row_ranges
            .get(row as usize)
            .copied()
    }

    pub fn declared(&self) -> Option<u32> {
        self.declared
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn editable_comment(&self) -> Option<&str> {
        (self.finished && self.extended.is_none()).then_some(&self.comment)
    }

    pub fn parsed(&self) -> u32 {
        self.parsed
    }

    fn ready(&self) -> Result<(), XyzStreamError> {
        if self.failed {
            Err(XyzStreamError::Failed)
        } else if self.finished {
            Err(XyzStreamError::Finished)
        } else {
            Ok(())
        }
    }

    fn next_line(&self) -> u32 {
        self.lines.saturating_add(1)
    }

    fn line(
        &mut self,
        bytes: &[u8],
        emit: &mut impl FnMut(u32, DVec3, Element),
    ) -> Result<(), XyzStreamError> {
        let line = self.next_line();
        if bytes.len() > MAX_LINE_BYTES {
            return Err(XyzStreamError::LineTooLong { line });
        }
        let text = std::str::from_utf8(bytes).map_err(|_| XyzStreamError::InvalidUtf8 { line })?;
        if line == 1 {
            let size = text
                .trim_start_matches('\u{feff}')
                .trim()
                .parse::<u64>()
                .map_err(|_| XyzStreamError::InvalidCount)?;
            if !(1..=u64::from(MAX_STREAM_XYZ_ATOMS)).contains(&size) {
                return Err(XyzStreamError::CountOutOfRange);
            }
            self.declared = Some(size as u32);
        } else if line == 2 {
            if let Some(ext) = &mut self.extended {
                ext.set_header(text)
                    .map_err(|reason| XyzStreamError::ExtendedError { line, reason })?;
            } else if ["Properties", "Lattice"].iter().any(|key| {
                text.match_indices(key).any(|(i, token)| {
                    let first = i == 0 || text.as_bytes()[i - 1].is_ascii_whitespace();
                    first && text[i + token.len()..].trim_start().starts_with('=')
                })
            }) {
                return Err(XyzStreamError::ExtendedXyz);
            } else {
                self.comment = text.strip_suffix('\r').unwrap_or(text).to_owned();
            }
        } else if Some(self.parsed) == self.declared {
            if !text.trim().is_empty() {
                return Err(XyzStreamError::ExtraData { line });
            }
        } else if let Some(ext) = &mut self.extended {
            let (position, element) = ext
                .parse_row(text)
                .map_err(|reason| XyzStreamError::ExtendedError { line, reason })?;
            let id = self.parsed;
            self.parsed += 1;
            emit(id, position, element);
        } else {
            let invalid = || XyzStreamError::InvalidAtom { line };
            let mut fields = text.split_ascii_whitespace();
            let symbol = fields.next().ok_or_else(invalid)?;
            let element = self
                .last_element
                .filter(|e| e.symbol() == symbol)
                .or_else(|| Element::parse(symbol))
                .ok_or_else(invalid)?;
            let mut coords = [0.0; 3];
            for coord in &mut coords {
                *coord = fields
                    .next()
                    .and_then(short_coordinate)
                    .filter(|n| n.is_finite() && n.abs() <= 1.0e12)
                    .ok_or_else(invalid)?;
            }
            if fields.next().is_some() {
                return Err(invalid());
            }
            let id = self.parsed;
            self.parsed += 1;
            self.last_element = Some(element);
            emit(id, DVec3::from_array(coords), element);
        }
        if let Some(ext) = &mut self.extended {
            ext.cursor += bytes.len() as u64 + 1;
        }
        self.lines = line;
        Ok(())
    }

    fn append(&mut self, bytes: &[u8]) -> Result<(), XyzStreamError> {
        if bytes.len() > MAX_LINE_BYTES - self.carry.len() {
            return Err(XyzStreamError::LineTooLong {
                line: self.next_line(),
            });
        }
        self.carry.extend_from_slice(bytes);
        Ok(())
    }

    fn flush(&mut self, emit: &mut impl FnMut(u32, DVec3, Element)) -> Result<(), XyzStreamError> {
        let mut carry = std::mem::take(&mut self.carry);
        let result = self.line(&carry, emit);
        carry.clear();
        self.carry = carry;
        result
    }

    pub fn feed(
        &mut self,
        input: &[u8],
        mut emit: impl FnMut(u32, DVec3, Element),
    ) -> Result<(), XyzStreamError> {
        self.ready()?;
        let result = (|| {
            let mut start = 0;
            for end in memchr::memchr_iter(b'\n', input) {
                let bytes = &input[start..end];
                if self.carry.is_empty() {
                    self.line(bytes, &mut emit)?;
                } else {
                    self.append(bytes)?;
                    self.flush(&mut emit)?;
                }
                start = end + 1;
            }
            self.append(&input[start..])
        })();
        self.failed = result.is_err();
        result
    }

    pub fn finish(
        &mut self,
        mut emit: impl FnMut(u32, DVec3, Element),
    ) -> Result<(), XyzStreamError> {
        self.ready()?;
        let result = (|| {
            if !self.carry.is_empty() {
                self.flush(&mut emit)?;
            }
            let expected = self.declared.ok_or(XyzStreamError::InvalidCount)?;
            if self.lines < 2 {
                return Err(XyzStreamError::MissingComment);
            }
            if self.parsed != expected {
                return Err(XyzStreamError::Truncated {
                    expected,
                    parsed: self.parsed,
                });
            }
            Ok(())
        })();
        self.failed = result.is_err();
        self.finished = result.is_ok();
        if self.finished {
            if let Some(ext) = &mut self.extended {
                // Duplicate detection is needed only during ingest.
                ext.seen_ids = HashSet::new();
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_coordinate_matches_standard_parser_bits() {
        let same = |text: &str| assert_eq!(
            short_coordinate(text).map(f64::to_bits),
            text.parse::<f64>().ok().map(f64::to_bits), "{text}"
        );
        for v in ["-0", "-0.", "-.0", "+.5", "1.", ".", "+.", "", "1.2.3", "+", "0000000000000000",
            "001000000000000.5", "999999999999999", "9999999999999999", "9007199254740993",
            "-1e-40", "1e999", ".1e-100", "1_2.5", "inf", "NaN", " 2", "1.0000000000000005"]
        {
            same(v);
        }
        let mut value = 61u64;
        for i in 0..40_000u64 {
            value = value.wrapping_mul(6364136223846793005).wrapping_add(1);
            let source = format!("{:015}", value % 1_000_000_000_000_000);
            let split = (i % 16) as usize;
            let sign = ["", "-", "+"][(i % 3) as usize];
            same(&format!("{sign}{}.{}", &source[..split], &source[split..]));
        }
    }

    #[test]
    fn explicit_formal_charge_does_not_use_partial_charge() {
        let mut reader = XyzStream::extended();
        reader.feed(b"2\nProperties=charge:R:1:species:S:1:pos:R:3:formal_charge:I:1\n0.32 N 0 0 0 1\n-0.32 O 1 0 0 -1", |_,_,_|{}).unwrap();
        reader.finish(|_, _, _| {}).unwrap();
        assert_eq!(reader.formal_charges(), Some(&[1, -1][..]));
        let mut reader = XyzStream::extended();
        reader
            .feed(
                b"1\nProperties=species:S:1:pos:R:3:charge:R:1\nN 0 0 0 0.5\n",
                |_, _, _| {},
            )
            .unwrap();
        reader.finish(|_, _, _| {}).unwrap();
        assert_eq!(reader.formal_charges(), None);
    }

    #[test]
    fn extxyz_keeps_property_order_ids_and_crlf_source_spans_in_all_splits() {
        let header = r#"Lattice="2 0 0 1 3 0 -1 1 4" pbc="T F T" Properties=id:I:1:forces:R:3:species:S:1:pos:R:3:active:L:1:note:S:1 energy=-1.7"#;
        let first = "9007199254740993 1 2 3 Fe 1 2 2 T 初始";
        let second = "-9 0 0 0 H 0.25 0.5 0.75 F plain";
        let text = format!("\u{feff}2\r\n{header}\r\n{first}\r\n{second}");
        for chunk_size in 1..=text.len() + 1 {
            let mut reader = XyzStream::extended();
            let mut atoms = Vec::new();
            for chunk in text.as_bytes().chunks(chunk_size) {
                reader
                    .feed(chunk, |row, p, e| atoms.push((row, p, e.symbol())))
                    .unwrap();
            }
            reader
                .finish(|row, p, e| atoms.push((row, p, e.symbol())))
                .unwrap();
            assert_eq!(
                atoms,
                [
                    (0, DVec3::new(1.0, 2.0, 2.0), "Fe"),
                    (1, DVec3::new(0.25, 0.5, 0.75), "H")
                ]
            );
            assert_eq!(reader.source_id(0), Some(9_007_199_254_740_993));
            assert_eq!(reader.source_id(1), Some(-9));
            assert_eq!(reader.header().unwrap().pbc, Some([true, false, true]));
            assert_eq!(&reader.header().unwrap().metadata[0].value, "-1.7");
            for (index, expected) in [format!("{first}\r"), second.into()]
                .into_iter()
                .enumerate()
            {
                let [lo, hi] = reader.source_row_range(index as u32).unwrap();
                assert_eq!(&text[lo as usize..hi as usize], expected);
            }
        }
    }

    #[test]
    fn extxyz_rejects_duplicate_ids_invalid_auxiliary_types_extra_frames_and_columns() {
        for rows in [
            "7 H 0 0 0 F\n7 H 1 1 1 T\n",
            "7 H 0 0 0 maybe\n8 H 1 1 1 T\n",
            "7 H 0 0 0\n8 H 1 1 1 T\n",
            "7 H 0 0 0 F extra\n8 H 1 1 1 T\n",
            "7 H 0 0 0 F\n8 H 1 1 1 T\n1\ncomment\nH 0 0 0\n",
        ] {
            let text = format!("2\nProperties=id:I:1:species:S:1:pos:R:3:active:L:1\n{rows}");
            let mut reader = XyzStream::extended();
            assert!(
                reader.feed(text.as_bytes(), |_, _, _| {}).is_err(),
                "{rows}"
            );
        }
    }

    #[test]
    fn streams_bom_crlf_unicode_and_exact_coordinates_at_every_boundary() {
        let data = "\u{feff}3\r\n纳米金\r\nAu -1.2e-4 2 -0\r\nAu 10 0 0\r\nC 0 0 9.123456789012345";
        for width in 1..=data.len() + 1 {
            let mut p = XyzStream::new();
            let mut got = Vec::new();
            {
                let mut push =
                    |id, pos: DVec3, element: Element| got.push((id, pos, element.symbol()));
                for chunk in data.as_bytes().chunks(width) {
                    p.feed(chunk, &mut push).unwrap();
                }
                assert_eq!(p.declared(), Some(3));
                assert_eq!(p.parsed(), 2);
                p.finish(&mut push).unwrap();
            }
            assert_eq!(
                got,
                vec![
                    (0, DVec3::new(-1.2e-4, 2.0, -0.0), "Au"),
                    (1, DVec3::new(10.0, 0.0, 0.0), "Au"),
                    (2, DVec3::new(0.0, 0.0, 9.123456789012345), "C")
                ]
            );
            assert!(got[0].1.z.is_sign_negative());
        }
    }

    #[test]
    fn count_is_incremental_and_no_large_allocation_is_made() {
        let mut p = XyzStream::new();
        p.feed(b"11200000", |_, _, _| unreachable!()).unwrap();
        assert_eq!(p.declared(), None);
        p.feed(b"\n", |_, _, _| unreachable!()).unwrap();
        assert_eq!(p.declared(), Some(11_200_000));
        assert!(p.carry.capacity() <= 64);
        let mut ids = Vec::new();
        p.feed(b"\nAu 0 0 0\nAu 1 2 3\n", |id, _, _| ids.push(id))
            .unwrap();
        assert_eq!(ids, [0, 1]);
        assert_eq!(
            p.finish(|_, _, _| unreachable!()),
            Err(XyzStreamError::Truncated {
                expected: 11_200_000,
                parsed: 2,
            })
        );
    }

    #[test]
    fn rejects_extra_frames_invalid_rows_and_metadata() {
        for (data, error) in [
            (
                &b"1\n\nH 0 0 0\n1\n\nH 0 0 0"[..],
                XyzStreamError::ExtraData { line: 4 },
            ),
            (
                &b"1\n\nH 0 0 0 +\n"[..],
                XyzStreamError::InvalidAtom { line: 3 },
            ),
            (
                &b"1\n\nH 0 NaN 0\n"[..],
                XyzStreamError::InvalidAtom { line: 3 },
            ),
            (
                &b"1\n\nH 0 -1e13 0\n"[..],
                XyzStreamError::InvalidAtom { line: 3 },
            ),
            (
                &b"1\n\nXx 0 0 0\n"[..],
                XyzStreamError::InvalidAtom { line: 3 },
            ),
            (
                &b"1\nProperties=species:S:1:pos:R:3\n"[..],
                XyzStreamError::ExtendedXyz,
            ),
            (&b"1\n\xff\n"[..], XyzStreamError::InvalidUtf8 { line: 2 }),
            (&b"20000001\n"[..], XyzStreamError::CountOutOfRange),
            (&b"0\n"[..], XyzStreamError::CountOutOfRange),
        ] {
            let mut p = XyzStream::new();
            assert_eq!(p.feed(data, |_, _, _| {}), Err(error));
            assert_eq!(p.finish(|_, _, _| {}), Err(XyzStreamError::Failed));
        }
    }

    #[test]
    fn caps_fragment_storage_and_accepts_trailing_blank_lines() {
        let mut p = XyzStream::new();
        p.feed(b"1\n", |_, _, _| unreachable!()).unwrap();
        p.feed(&vec![b' '; MAX_LINE_BYTES], |_, _, _| unreachable!())
            .unwrap();
        assert_eq!(
            p.feed(b" ", |_, _, _| unreachable!()),
            Err(XyzStreamError::LineTooLong { line: 2 })
        );
        let mut p = XyzStream::new();
        p.feed(b"1\n\nH 0 0 0\n\r\n \t", |_, _, _| {}).unwrap();
        p.finish(|_, _, _| {}).unwrap();
        assert_eq!(p.feed(b"\n", |_, _, _| {}), Err(XyzStreamError::Finished));
    }
}
