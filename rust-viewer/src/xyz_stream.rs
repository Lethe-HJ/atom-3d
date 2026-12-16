//! A bounded, incremental parser for one plain XYZ frame.

use crate::structure::Element;
use glam::DVec3;
use std::fmt;

pub const MAX_STREAM_XYZ_ATOMS: u32 = 20_000_000;
const MAX_LINE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XyzStreamError {
    InvalidCount,
    CountOutOfRange,
    MissingComment,
    ExtendedXyz,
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
            Self::ExtendedXyz => f.write_str("暂不支持 ExtXYZ 元数据。"),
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
    failed: bool,
    finished: bool,
}

impl XyzStream {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn declared(&self) -> Option<u32> {
        self.declared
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
            if text.contains("Properties=") || text.contains("Lattice=") {
                return Err(XyzStreamError::ExtendedXyz);
            }
        } else if Some(self.parsed) == self.declared {
            if !text.trim().is_empty() {
                return Err(XyzStreamError::ExtraData { line });
            }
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
                    .and_then(|s| s.parse::<f64>().ok())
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
            let mut lines = input.split(|&b| b == b'\n').peekable();
            while let Some(bytes) = lines.next() {
                if lines.peek().is_none() {
                    self.append(bytes)?;
                } else if self.carry.is_empty() {
                    self.line(bytes, &mut emit)?;
                } else {
                    self.append(bytes)?;
                    self.flush(&mut emit)?;
                }
            }
            Ok(())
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
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
