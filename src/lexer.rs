use crate::ast::BracketKind;
use crate::dialect::{DialectConfig, BLOCK_COMMENT_CLOSE, BLOCK_COMMENT_OPEN};
use crate::error::{ErrorDetails, ParseError, ParseErrorCode};
use crate::span::{Position, Span};
use crate::trivia::{Comment, CommentKind};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Open(BracketKind),
    Close(BracketKind),
    Symbol(String),
    Integer(i64),
    Float(f64),
    String(String),
    Boolean(bool),
    Keyword(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

pub struct Lexer<'a> {
    iter: std::str::CharIndices<'a>,
    lookahead: Option<(usize, char)>,
    pos: Position,
    dialect: &'a DialectConfig,
    collect_comments: bool,
    comments: Vec<Comment>,
}

impl<'a> Lexer<'a> {
    pub fn new(input: &'a str, dialect: &'a DialectConfig) -> Self {
        let mut iter = input.char_indices();
        let lookahead = iter.next();
        Lexer {
            iter,
            lookahead,
            pos: Position::start(),
            dialect,
            collect_comments: false,
            comments: Vec::new(),
        }
    }

    /// Enable (or disable) collection of comment trivia.
    pub const fn with_collect_comments(mut self, collect: bool) -> Self {
        self.collect_comments = collect;
        self
    }

    /// Return the comments collected so far, in source order.
    pub fn take_comments(&mut self) -> Vec<Comment> {
        std::mem::take(&mut self.comments)
    }

    pub const fn position(&self) -> Position {
        self.pos
    }

    fn bump(&mut self) -> Option<(usize, char)> {
        let current = self.lookahead;
        if let Some((idx, ch)) = current {
            // advance position according to ch
            if ch == '\n' {
                self.pos.line += 1;
                self.pos.column = 1;
            } else {
                self.pos.column += 1;
            }
            // byte offset always reflects the index of the *next* character
            self.pos.byte = u32::try_from(idx + ch.len_utf8()).unwrap_or(u32::MAX);
        }
        self.lookahead = self.iter.next();
        current
    }

    fn peek(&self) -> Option<(usize, char)> {
        self.lookahead
    }

    /// Whether the upcoming input starts with `s` (without consuming it).
    fn starts_with(&self, s: &str) -> bool {
        let mut it = self.iter.clone();
        let mut nxt = self.lookahead;
        for want in s.chars() {
            match nxt {
                Some((_, c)) if c == want => nxt = it.next(),
                _ => return false,
            }
        }
        true
    }

    fn span_from(&self, start: Position) -> Span {
        Span::new(start, self.pos)
    }

    fn skip_whitespace_and_comments(&mut self) -> Result<(), ParseError> {
        loop {
            let mut advanced = false;
            while let Some((_idx, ch)) = self.peek() {
                if ch.is_whitespace() {
                    self.bump();
                    advanced = true;
                } else {
                    break;
                }
            }

            if self.dialect.enable_comments {
                if let Some((_idx, ch)) = self.peek() {
                    if ch == self.dialect.comment_prefix {
                        let start = self.pos;
                        self.bump();
                        let mut text = String::new();
                        while let Some((_i, ch)) = self.peek() {
                            if ch == '\n' {
                                break;
                            }
                            self.bump();
                            text.push(ch);
                        }
                        if text.ends_with('\r') {
                            text.pop();
                        }
                        let end = self.pos;
                        if self.collect_comments {
                            self.comments.push(Comment {
                                kind: CommentKind::Line,
                                text,
                                span: Span::new(start, end),
                            });
                        }
                        advanced = true;
                    }
                }
            }

            if self.dialect.enable_block_comments && self.starts_with(BLOCK_COMMENT_OPEN) {
                let start = self.pos;
                self.bump();
                self.bump();
                let mut depth = 1usize;
                let mut text = String::new();
                loop {
                    if self.starts_with(BLOCK_COMMENT_OPEN) {
                        depth += 1;
                        self.bump();
                        self.bump();
                        text.push_str(BLOCK_COMMENT_OPEN);
                    } else if self.starts_with(BLOCK_COMMENT_CLOSE) {
                        depth -= 1;
                        self.bump();
                        self.bump();
                        if depth == 0 {
                            break;
                        }
                        text.push_str(BLOCK_COMMENT_CLOSE);
                    } else if let Some((_, ch)) = self.peek() {
                        self.bump();
                        text.push(ch);
                    } else {
                        let span = Span::new(start, self.pos);
                        return Err(ParseError::new(
                            ParseErrorCode::UnterminatedBlockComment,
                            "Unterminated block comment",
                            span,
                        ));
                    }
                }
                let end = self.pos;
                if self.collect_comments {
                    self.comments.push(Comment {
                        kind: CommentKind::Block,
                        text,
                        span: Span::new(start, end),
                    });
                }
                advanced = true;
            }

            if !advanced {
                break;
            }
        }
        Ok(())
    }

    pub fn next_token(&mut self) -> Result<Option<Token>, ParseError> {
        self.skip_whitespace_and_comments()?;

        let start_pos = self.pos;
        let (_idx, ch) = match self.peek() {
            Some(pair) => pair,
            None => return Ok(None),
        };

        if let Some(kind) =
            BracketKind::from_open_char(ch).filter(|kind| self.dialect.bracket_enabled(*kind))
        {
            self.bump();
            return Ok(Some(Token {
                kind: TokenKind::Open(kind),
                span: self.span_from(start_pos),
            }));
        }
        if let Some(kind) =
            BracketKind::from_close_char(ch).filter(|kind| self.dialect.bracket_enabled(*kind))
        {
            self.bump();
            return Ok(Some(Token {
                kind: TokenKind::Close(kind),
                span: self.span_from(start_pos),
            }));
        }
        if ch == '"' {
            return self.lex_string(start_pos);
        }

        // Fall back to generic atom.
        self.lex_atom(start_pos)
    }

    fn lex_string(&mut self, start_pos: Position) -> Result<Option<Token>, ParseError> {
        // consume opening quote
        self.bump();
        let mut buf = String::new();

        while let Some((_idx, ch)) = self.peek() {
            if ch == '"' {
                self.bump();
                let span = self.span_from(start_pos);
                return Ok(Some(Token {
                    kind: TokenKind::String(buf),
                    span,
                }));
            }
            if ch == '\\' {
                self.bump();
                match self.peek() {
                    Some((_eidx, esc)) => {
                        self.bump();
                        let translated = match esc {
                            'n' => '\n',
                            'r' => '\r',
                            't' => '\t',
                            '\\' => '\\',
                            '"' => '"',
                            other => {
                                let span = self.span_from(start_pos);
                                return Err(ParseError::with_details(
                                    ParseErrorCode::InvalidAtom,
                                    format!("Invalid string escape '\\{}'", other),
                                    span,
                                    ErrorDetails {
                                        expected: vec!["valid escape sequence".to_string()],
                                        found: Some(other.to_string()),
                                    },
                                ));
                            }
                        };
                        buf.push(translated);
                    }
                    None => {
                        let span = self.span_from(start_pos);
                        return Err(ParseError::new(
                            ParseErrorCode::UnterminatedString,
                            "Unterminated string literal",
                            span,
                        ));
                    }
                }
            } else {
                self.bump();
                buf.push(ch);
            }
        }

        let span = self.span_from(start_pos);
        Err(ParseError::new(
            ParseErrorCode::UnterminatedString,
            "Unterminated string literal",
            span,
        ))
    }

    fn lex_atom(&mut self, start_pos: Position) -> Result<Option<Token>, ParseError> {
        let mut buf = String::new();
        // consume characters until we hit whitespace, paren, or comment prefix
        loop {
            let ch_opt = self.peek().map(|(_idx, ch)| ch);
            match ch_opt {
                Some(ch)
                    if !ch.is_whitespace()
                        && !self.is_delimiter(ch)
                        && (!self.dialect.enable_comments || ch != self.dialect.comment_prefix)
                        && !(self.dialect.enable_block_comments
                            && self.starts_with(BLOCK_COMMENT_OPEN)) =>
                {
                    self.bump();
                    buf.push(ch);
                }
                _ => break,
            }
        }

        if buf.is_empty() {
            // This should not happen, but guard against infinite loops.
            let span = self.span_from(start_pos);
            return Err(ParseError::with_details(
                ParseErrorCode::InvalidAtom,
                "Failed to lex atom",
                span,
                ErrorDetails {
                    expected: vec!["atom".to_string()],
                    found: None,
                },
            ));
        }

        let span = self.span_from(start_pos);

        // classify atom
        if self.dialect.enable_booleans && (buf == "true" || buf == "false") {
            return Ok(Some(Token {
                kind: TokenKind::Boolean(buf == "true"),
                span,
            }));
        }

        if self.dialect.enable_keywords && buf.starts_with(':') && buf.len() > 1 {
            return Ok(Some(Token {
                kind: TokenKind::Keyword(buf[1..].to_string()),
                span,
            }));
        }

        if let Some(int_token) = self.try_lex_integer(&buf, span) {
            return Ok(Some(int_token));
        }

        if self.dialect.enable_floats {
            if let Some(float_token) = self.try_lex_float(&buf, span) {
                return Ok(Some(float_token));
            }
        }

        Ok(Some(Token {
            kind: TokenKind::Symbol(buf),
            span,
        }))
    }

    /// Whether `ch` acts as a list delimiter under this dialect.
    /// Parentheses always do. Square brackets and braces do only
    /// when their dialect flag is set. Otherwise they are symbol text.
    fn is_delimiter(&self, ch: char) -> bool {
        match BracketKind::from_open_char(ch).or_else(|| BracketKind::from_close_char(ch)) {
            Some(kind) => self.dialect.bracket_enabled(kind),
            None => false,
        }
    }
    fn try_lex_integer(&self, text: &str, span: Span) -> Option<Token> {
        let mut chars = text.chars();
        if let Some(first) = chars.next() {
            if first == '-' {
                if chars.clone().all(|c| c.is_ascii_digit()) {
                    if let Ok(value) = text.parse::<i64>() {
                        return Some(Token {
                            kind: TokenKind::Integer(value),
                            span,
                        });
                    }
                }
            } else if first.is_ascii_digit() && chars.all(|c| c.is_ascii_digit()) {
                if let Ok(value) = text.parse::<i64>() {
                    return Some(Token {
                        kind: TokenKind::Integer(value),
                        span,
                    });
                }
            }
        }
        None
    }

    fn try_lex_float(&self, text: &str, span: Span) -> Option<Token> {
        let mut chars = text.chars();
        let first = chars.next()?;
        let starts_with_digit = match first {
            '-' => chars.next()?.is_ascii_digit(),
            c => c.is_ascii_digit(),
        };
        if !starts_with_digit {
            return None;
        }
        // A float must contain a decimal point or an exponent; otherwise it is an integer
        // or a plain symbol (e.g. `nan`, `inf`).
        if !text.contains('.') && !text.contains('e') && !text.contains('E') {
            return None;
        }
        // Overflow (`1e999` -> inf) stays a symbol: a Float atom is always finite.
        if let Ok(value) = text.parse::<f64>().map_err(|_| ()).and_then(|v| {
            if v.is_finite() {
                Ok(v)
            } else {
                Err(())
            }
        }) {
            return Some(Token {
                kind: TokenKind::Float(value),
                span,
            });
        }
        None
    }
}
