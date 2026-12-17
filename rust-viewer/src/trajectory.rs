//! Byte index for local single- or multi-frame XYZ/ExtXYZ. Indexing is one
//! sequential pass and does not allocate atoms. Frame contents are validated
//! separately with the single-frame parser upon decode.
use crate::xyz_stream::MAX_STREAM_XYZ_ATOMS;
use std::fmt;

pub const MAX_TRAJECTORY_BYTES: u32 = 2_147_483_648;
pub const MAX_TRAJECTORY_FRAMES: usize = 1_000_000;
const MAX_LINE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSpan {
    pub start: u32,
    pub end: u32,
    pub atoms: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexProblem {
    ByteLimit,
    FrameLimit,
    LineLimit,
    InvalidCount,
    EmptyRow,
    DataAfterTrailingBlanks,
    Truncated,
    EmptyFile,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexError {
    pub frame: usize,
    pub byte: u32,
    pub kind: IndexProblem,
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            IndexProblem::ByteLimit => "轨迹文件超过 2 GiB",
            IndexProblem::FrameLimit => "轨迹超过 100 万帧",
            IndexProblem::LineLimit => "单行超过 64 KiB",
            IndexProblem::InvalidCount => "帧标题应为有效原子数",
            IndexProblem::EmptyRow => "声明的原子行为空",
            IndexProblem::DataAfterTrailingBlanks => "帧之间不能有空行",
            IndexProblem::Truncated => "最后一帧不完整",
            IndexProblem::EmptyFile => "未找到有效帧",
            IndexProblem::Closed => "轨迹索引已经结束",
        };
        write!(
            f,
            "{kind}（第 {} 帧，字节 {}）。",
            self.frame + 1,
            self.byte
        )
    }
}

impl std::error::Error for IndexError {}

#[derive(Default)]
enum Phase {
    #[default]
    Count,
    Header {
        start: u32,
        atoms: u32,
    },
    Rows {
        start: u32,
        atoms: u32,
        remaining: u32,
    },
    Trailing,
}

#[derive(Default)]
pub struct TrajectoryIndex {
    bytes_seen: u32,
    line_start: u32,
    carry: Vec<u8>,
    phase: Phase,
    frames: Vec<FrameSpan>,
    closed: bool,
}

impl TrajectoryIndex {
    pub fn frames(&self) -> &[FrameSpan] {
        &self.frames
    }

    fn problem(&self, kind: IndexProblem) -> IndexError {
        IndexError {
            frame: self.frames.len(),
            byte: self.line_start,
            kind,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<(), IndexError> {
        if self.closed {
            return Err(self.problem(IndexProblem::Closed));
        }
        let total = u64::from(self.bytes_seen) + bytes.len() as u64;
        if total > u64::from(MAX_TRAJECTORY_BYTES) {
            self.closed = true;
            return Err(self.problem(IndexProblem::ByteLimit));
        }
        self.bytes_seen = total as u32;
        let outcome = (|| {
            let mut pieces = bytes.split(|&b| b == b'\n').peekable();
            while let Some(piece) = pieces.next() {
                if piece.len() > MAX_LINE_BYTES - self.carry.len() {
                    return Err(self.problem(IndexProblem::LineLimit));
                }
                if pieces.peek().is_none() {
                    self.carry.extend_from_slice(piece);
                } else if self.carry.is_empty() {
                    self.line(piece, true)?;
                } else {
                    self.carry.extend_from_slice(piece);
                    self.flush(true)?;
                }
            }
            Ok(())
        })();
        self.closed = outcome.is_err();
        outcome
    }

    pub fn finish(&mut self) -> Result<(), IndexError> {
        if self.closed {
            return Err(self.problem(IndexProblem::Closed));
        }
        self.closed = true;
        if !self.carry.is_empty() {
            self.flush(false)?;
        }
        if matches!(self.phase, Phase::Header { .. } | Phase::Rows { .. }) {
            return Err(self.problem(IndexProblem::Truncated));
        }
        if self.frames.is_empty() {
            return Err(self.problem(IndexProblem::EmptyFile));
        }
        Ok(())
    }

    fn flush(&mut self, newline: bool) -> Result<(), IndexError> {
        let mut carry = std::mem::take(&mut self.carry);
        let outcome = self.line(&carry, newline);
        carry.clear();
        self.carry = carry;
        outcome
    }

    fn line(&mut self, line: &[u8], newline: bool) -> Result<(), IndexError> {
        let start = self.line_start;
        let end = start + line.len() as u32 + u32::from(newline);
        let blank = || line.iter().all(u8::is_ascii_whitespace);
        self.phase = match self.phase {
            Phase::Count => {
                if blank() && !self.frames.is_empty() {
                    Phase::Trailing
                } else {
                    if self.frames.len() >= MAX_TRAJECTORY_FRAMES {
                        return Err(self.problem(IndexProblem::FrameLimit));
                    }
                    let count = if start == 0 {
                        line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line)
                    } else {
                        line
                    };
                    let atoms = std::str::from_utf8(count)
                        .ok()
                        .and_then(|s| {
                            let s = s.trim_ascii();
                            (!s.is_empty() && s.bytes().all(|v| v.is_ascii_digit()))
                                .then(|| s.parse::<u32>().ok())
                                .flatten()
                        })
                        .filter(|n| (1..=MAX_STREAM_XYZ_ATOMS).contains(n))
                        .ok_or_else(|| self.problem(IndexProblem::InvalidCount))?;
                    Phase::Header { start, atoms }
                }
            }
            Phase::Header { start, atoms } => Phase::Rows {
                start,
                atoms,
                remaining: atoms,
            },
            Phase::Rows {
                start,
                atoms,
                remaining,
            } => {
                if blank() {
                    return Err(self.problem(IndexProblem::EmptyRow));
                }
                if remaining == 1 {
                    self.frames.push(FrameSpan { start, end, atoms });
                    Phase::Count
                } else {
                    Phase::Rows {
                        start,
                        atoms,
                        remaining: remaining - 1,
                    }
                }
            }
            Phase::Trailing => {
                if !blank() {
                    return Err(self.problem(IndexProblem::DataAfterTrailingBlanks));
                }
                Phase::Trailing
            }
        };
        self.line_start = end;
        Ok(())
    }
}

/// Choose a row only inside the matching frame, or use an explicit source ID.
/// The owning file/job scopes this value; clear it when opening another file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKey {
    FrameRow { frame: u32, row: u32 },
    FileId(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionMatch {
    Cleared,
    IdentityUnavailable,
    Absent,
    PresentNotDrawn { row: u32 },
    Drawn { row: u32, sample_slot: usize },
}

impl SelectionKey {
    /// `find_id` queries the fully decoded frame, not the bounded view sample.
    /// `None` means no explicit identity schema; `Some(None)` means ID absent.
    pub fn resolve(
        self,
        frame: u32,
        drawn_rows: &[u32],
        find_id: impl FnOnce(i64) -> Option<Option<u32>>,
    ) -> SelectionMatch {
        let row = match self {
            Self::FrameRow { frame: source, row } if source == frame => row,
            Self::FrameRow { .. } => return SelectionMatch::Cleared,
            Self::FileId(id) => match find_id(id) {
                None => return SelectionMatch::IdentityUnavailable,
                Some(None) => return SelectionMatch::Absent,
                Some(Some(row)) => row,
            },
        };
        match drawn_rows.iter().position(|&drawn| drawn == row) {
            Some(sample_slot) => SelectionMatch::Drawn { row, sample_slot },
            None => SelectionMatch::PresentNotDrawn { row },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xyz_stream::XyzStream;

    const DATA: &str = concat!(
        "2\r\nProperties=species:S:1:pos:R:3:id:I:1 label=\"α\" step=0\r\nLi 1.1 0 0 9007199254740992\r\nLi 5.9 0 0 9007199254740993\r\n",
        "2\nProperties=id:I:1:pos:R:3:species:S:1 step=5\n9007199254740993 6.9 0 0 Li\n9007199254740992 2.1 0 0 Li\n",
        "1\nProperties=species:S:1:pos:R:3:id:I:1 step=10\nLi 3.1 0 0 9007199254740992",
    );

    #[test]
    fn indexes_mixed_newlines_and_utf8_without_copying_frame_data() {
        for size in 1..=DATA.len() + 1 {
            let mut index = TrajectoryIndex::default();
            for chunk in DATA.as_bytes().chunks(size) {
                index.feed(chunk).unwrap();
            }
            index.finish().unwrap();
            assert_eq!(
                index.frames(),
                &[
                    FrameSpan {
                        start: 0,
                        end: 118,
                        atoms: 2
                    },
                    FrameSpan {
                        start: 118,
                        end: 221,
                        atoms: 2
                    },
                    FrameSpan {
                        start: 221,
                        end: 296,
                        atoms: 1
                    },
                ]
            );
        }
    }

    #[test]
    fn seeks_out_of_order_preserving_exact_id_and_distinguishing_hidden_from_absent() {
        let mut index = TrajectoryIndex::default();
        index.feed(DATA.as_bytes()).unwrap();
        index.finish().unwrap();
        let key = SelectionKey::FileId(9_007_199_254_740_993);
        for (frame, expected, expected_x) in [
            (0, Some(1), Some(5.9)),
            (1, Some(0), Some(6.9)),
            (2, None, None),
            (0, Some(1), Some(5.9)),
        ] {
            let span = index.frames()[frame as usize];
            let mut parser = XyzStream::extended();
            let mut positions = Vec::new();
            let bytes = &DATA.as_bytes()[span.start as usize..span.end as usize];
            parser.feed(bytes, |_, p, _| positions.push(p)).unwrap();
            parser.finish(|_, p, _| positions.push(p)).unwrap();
            let resolver = |key| Some((0..span.atoms).find(|&i| parser.source_id(i) == Some(key)));
            assert_eq!(resolver(9_007_199_254_740_993), Some(expected));
            if let Some(row) = expected {
                assert_eq!(Some(positions[row as usize].x), expected_x);
                assert_eq!(
                    key.resolve(frame, &[], resolver),
                    SelectionMatch::PresentNotDrawn { row }
                );
                assert_eq!(
                    key.resolve(frame, &[row], resolver),
                    SelectionMatch::Drawn {
                        row,
                        sample_slot: 0
                    }
                );
            } else {
                assert_eq!(key.resolve(frame, &[0], resolver), SelectionMatch::Absent);
            }
            assert_eq!(
                key.resolve(frame, &[0], |_| None),
                SelectionMatch::IdentityUnavailable
            );
        }
        let row_only = SelectionKey::FrameRow { frame: 0, row: 1 };
        assert_eq!(
            row_only.resolve(1, &[1], |_| unreachable!()),
            SelectionMatch::Cleared
        );
    }

    #[test]
    fn index_rejects_bad_counts_truncated_frames_and_interior_empty_lines() {
        for (data, expected) in [
            ("1\ncomment\n", IndexProblem::Truncated),
            ("0\ncomment", IndexProblem::InvalidCount),
            ("2\n\nA 0 0 0\n\n", IndexProblem::EmptyRow),
            (
                "1\n\nA 0 0 0\n\n1\n\nA 0 0 0",
                IndexProblem::DataAfterTrailingBlanks,
            ),
            ("", IndexProblem::EmptyFile),
        ] {
            let mut index = TrajectoryIndex::default();
            let err = index
                .feed(data.as_bytes())
                .and_then(|_| index.finish())
                .unwrap_err();
            assert_eq!(err.kind, expected, "{data:?}");
        }
        let mut index = TrajectoryIndex::default();
        index.feed(b"1\n\nH 0 0 0\n   \n\t\n").unwrap();
        index.finish().unwrap();
        assert_eq!(
            index.frames(),
            &[FrameSpan {
                start: 0,
                end: 11,
                atoms: 1
            }]
        );
    }
}
