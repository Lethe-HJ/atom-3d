//! Bounded streaming lexer for the viewer's ASCII CIF 1.1 subset.
//! Block, loop and scientific validation belong to the consumer.
use std::fmt;

const MAX_TOKEN: usize = 4096;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Token<'a> {
    Bare(&'a str),
    Quoted(&'a str),
    /// The preview does not interpret or retain semicolon text bodies.
    Text,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct LexError {
    pub offset: u64,
    pub reason: &'static str,
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CIF at byte {}: {}", self.offset, self.reason)
    }
}

impl std::error::Error for LexError {}

#[derive(Debug, Clone, Copy)]
enum State {
    Gap,
    Comment,
    Bare,
    Quote { delim: u8, maybe_end: bool },
    Text,
    AfterText,
}

pub struct Lexer {
    state: State,
    column_one: bool,
    bytes: Vec<u8>,
    start: u64,
    offset: u64,
}

impl Default for Lexer {
    fn default() -> Self {
        Self {
            state: State::Gap,
            column_one: true,
            bytes: Vec::new(),
            start: 0,
            offset: 0,
        }
    }
}

impl Lexer {
    fn fail(&self, reason: &'static str) -> LexError {
        LexError {
            offset: self.offset,
            reason,
        }
    }

    fn add(&mut self, byte: u8) -> Result<(), LexError> {
        if self.bytes.len() == MAX_TOKEN {
            return Err(self.fail("short token exceeds 4096 bytes"));
        }
        self.bytes.push(byte);
        Ok(())
    }

    fn emit<E>(
        &mut self,
        quoted: bool,
        sink: &mut impl FnMut(u64, Token<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        let value = std::str::from_utf8(&self.bytes).expect("CIF lexer stores ASCII only");
        sink(
            self.start,
            if quoted {
                Token::Quoted(value)
            } else {
                Token::Bare(value)
            },
        )?;
        self.bytes.clear();
        Ok(())
    }

    /// Stream tokens into a staging parser. Discard the lexer and staged result
    /// on error; tokens emitted before EOF are not a validated document.
    pub fn push<E: From<LexError>>(
        &mut self,
        input: &[u8],
        sink: &mut impl FnMut(u64, Token<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        for &byte in input {
            let newline = matches!(byte, b'\r' | b'\n');
            let space = newline || matches!(byte, b' ' | b'\t');
            if !space && !(b'!'..=b'~').contains(&byte) {
                return Err(self.fail("unsupported non-ASCII or control byte").into());
            }
            match self.state {
                State::Gap if space => {}
                State::Gap => {
                    self.start = self.offset;
                    self.state = match byte {
                        b'#' => State::Comment,
                        b'\'' | b'"' => State::Quote {
                            delim: byte,
                            maybe_end: false,
                        },
                        b';' if self.column_one => State::Text,
                        b'[' | b']' | b'$' => {
                            return Err(self.fail("unsupported token prefix").into())
                        }
                        _ => {
                            self.add(byte)?;
                            State::Bare
                        }
                    }
                }
                State::Comment => {
                    if newline {
                        self.state = State::Gap;
                    }
                }
                State::Bare => {
                    if space {
                        self.emit(false, sink)?;
                        self.state = State::Gap;
                    } else {
                        self.add(byte)?;
                    }
                }
                State::Quote { delim, maybe_end } => {
                    if maybe_end && space {
                        self.emit(true, sink)?;
                        self.state = State::Gap;
                    } else {
                        if newline {
                            return Err(self.fail("quoted value crosses a physical line").into());
                        }
                        if maybe_end {
                            self.add(delim)?;
                        }
                        if byte != delim {
                            self.add(byte)?;
                        }
                        self.state = State::Quote {
                            delim,
                            maybe_end: byte == delim,
                        };
                    }
                }
                State::Text => {
                    if self.column_one && byte == b';' {
                        self.state = State::AfterText;
                    }
                }
                State::AfterText => {
                    if !space {
                        return Err(self
                            .fail("expected whitespace after closing semicolon")
                            .into());
                    }
                    sink(self.start, Token::Text)?;
                    self.state = State::Gap;
                }
            }
            self.column_one = newline;
            self.offset += 1;
        }
        Ok(())
    }

    pub fn finish<E: From<LexError>>(
        mut self,
        sink: &mut impl FnMut(u64, Token<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        match self.state {
            State::Gap | State::Comment => Ok(()),
            State::Bare => self.emit(false, sink),
            State::Quote {
                maybe_end: true, ..
            } => self.emit(true, sink),
            State::AfterText => sink(self.start, Token::Text),
            State::Quote { .. } => Err(self.fail("unterminated quoted value").into()),
            State::Text => Err(self.fail("unterminated semicolon text field").into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(
        chunks: impl Iterator<Item = impl AsRef<[u8]>>,
    ) -> Result<Vec<(u64, char, String)>, LexError> {
        let mut l = Lexer::default();
        let mut tokens = Vec::new();
        let mut sink = |offset: u64, token: Token<'_>| -> Result<(), LexError> {
            let (kind, value) = match token {
                Token::Bare(s) => ('b', s),
                Token::Quoted(s) => ('q', s),
                Token::Text => ('t', ""),
            };
            tokens.push((offset, kind, value.to_owned()));
            Ok(())
        };
        for chunk in chunks {
            l.push(chunk.as_ref(), &mut sink)?;
        }
        l.finish(&mut sink)?;
        Ok(tokens)
    }

    #[test]
    fn fixture_has_one_real_block_and_atom_loop_spans_lines() {
        let input = include_bytes!("../tests/fixtures/cif-stream-crlf.cif");
        let expected = read([input.as_slice()].into_iter()).unwrap();
        for n in 0..=input.len() {
            assert_eq!(
                read([&input[..n], &input[n..]].into_iter()).unwrap(),
                expected
            );
        }
        assert_eq!(read(input.chunks(1)).unwrap(), expected);
        assert_eq!(
            expected
                .iter()
                .filter(|(_, k, s)| *k == 'b' && s.starts_with("data_"))
                .count(),
            1
        );
        assert_eq!(expected.iter().filter(|(_, k, _)| *k == 't').count(), 1);
        assert!(expected
            .iter()
            .any(|(_, k, s)| *k == 'q' && s == "a dog's # label"));
        assert_eq!(
            expected[expected.len() - 12..]
                .iter()
                .map(|(_, _, s)| s.as_str())
                .collect::<Vec<_>>(),
            ["C1", "C", "0.125", "0.25", "0.5", "1", "O1", "O", ".375", ".5", ".625", "1"]
        );
    }

    #[test]
    fn invalid_text_and_quote_are_never_successes() {
        for bytes in [
            b"_tag\n;text\n ;indented\n".as_slice(),
            b"_tag 'unterminated\n",
            b"_tag\n;x\n;broken",
        ] {
            assert!(read(bytes.chunks(1)).is_err());
        }
        assert!(read([b"\xff".as_slice()].into_iter()).is_err());
    }

    #[test]
    fn ignored_text_does_not_build_a_body_buffer() {
        let mut l = Lexer::default();
        let mut text_count = 0;
        let mut sink = |_: u64, t: Token<'_>| -> Result<(), LexError> {
            text_count += usize::from(t == Token::Text);
            Ok(())
        };
        l.push(b"_unused\n;\n", &mut sink).unwrap();
        for _ in 0..10_000 {
            l.push(b"123456 data_fake loop_\r\n", &mut sink).unwrap();
        }
        assert!(l.bytes.capacity() < 128);
        l.push(b";", &mut sink).unwrap();
        l.finish(&mut sink).unwrap();
        assert_eq!(text_count, 1);
        let oversized = vec![b'x'; MAX_TOKEN + 1];
        assert!(read(oversized.chunks(13)).is_err());
    }
}
