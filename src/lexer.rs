use crate::ast::BracketKind;
use crate::dialect::{BLOCK_COMMENT_CLOSE, BLOCK_COMMENT_OPEN, DialectConfig};
use crate::error::{ErrorDetails, ParseError, ParseErrorCode};
use crate::span::{Position, Span};
use crate::trivia::{Comment, CommentKind};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Open(BracketKind),
    Close(BracketKind),
    Symbol(String),
    Integer(i64),
    /// `<digits>u`, opt-in `uint_suffix`.
    Unsigned(u64),
    Float(f64),
    String(String),
    Boolean(bool),
    Keyword(String),
    /// Full text including prefix, opt-in `parameter_prefix`.
    Parameter(String),
    /// Exact value word, opt-in `value_words`.
    Word(String),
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

            if self.dialect.enable_comments
                && let Some((_idx, ch)) = self.peek()
                && ch == self.dialect.comment_prefix
            {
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

        let kind = classify_atom(&buf, self.dialect);
        Ok(Some(Token { kind, span }))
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
}

fn try_lex_unsigned(text: &str) -> Option<u64> {
    let digits = text.strip_suffix('u')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok()
}

fn try_lex_radix(text: &str) -> Option<i64> {
    let (neg, rest) = match text.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, text),
    };
    let (digits, radix) = if let Some(d) = rest.strip_prefix("0x") {
        (d, 16)
    } else {
        let d = rest.strip_prefix("0b")?;
        (d, 2)
    };
    if digits.is_empty() {
        return None;
    }
    let magnitude = u64::from_str_radix(digits, radix).ok()?;
    if neg {
        if magnitude == (i64::MAX as u64) + 1 {
            return Some(i64::MIN);
        }
        i64::try_from(magnitude).ok().and_then(|m| m.checked_neg())
    } else {
        i64::try_from(magnitude).ok()
    }
}

fn try_lex_integer(text: &str) -> Option<i64> {
    let mut chars = text.chars();
    if let Some(first) = chars.next() {
        if first == '-' {
            if chars.clone().all(|c| c.is_ascii_digit()) {
                return text.parse::<i64>().ok();
            }
        } else if first.is_ascii_digit() && chars.all(|c| c.is_ascii_digit()) {
            return text.parse::<i64>().ok();
        }
    }
    None
}

fn try_lex_float(text: &str) -> Option<f64> {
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
    // or a plain symbol.
    if !text.contains('.') && !text.contains('e') && !text.contains('E') {
        return None;
    }
    // Finite floats only; non-finite words are gated by `float_words`.
    text.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Classify atom text for both the strict lexer and the recovering scanner.
///
/// Fixed order: boolean → keyword → unsigned → radix → float words →
/// parameter → value word → integer → float → symbol.
/// Overflowing or unclassifiable text falls through to `Symbol`, never an error.
pub(crate) fn classify_atom(text: &str, dialect: &DialectConfig) -> TokenKind {
    if dialect.enable_booleans && (text == "true" || text == "false") {
        return TokenKind::Boolean(text == "true");
    }
    if dialect.enable_keywords && text.starts_with(':') && text.len() > 1 {
        return TokenKind::Keyword(text[1..].to_string());
    }
    if dialect.uint_suffix
        && let Some(n) = try_lex_unsigned(text)
    {
        return TokenKind::Unsigned(n);
    }
    if dialect.radix_integers
        && let Some(n) = try_lex_radix(text)
    {
        return TokenKind::Integer(n);
    }
    // `float_words` is an independent opt-in mode: it recognizes non-finite
    // words as floats even when `enable_floats` is false, because enabling the
    // word set is itself the consumer's explicit decision to accept them.
    if dialect.float_words {
        match text {
            "nan" => return TokenKind::Float(f64::NAN),
            "inf" => return TokenKind::Float(f64::INFINITY),
            "-inf" => return TokenKind::Float(f64::NEG_INFINITY),
            _ => {}
        }
    }
    // A configured prefix shadows every later classification for matching
    // text: because parameter runs before integer/float/value-word stages,
    // choosing a prefix that is also a numeric sign (e.g. '-') turns negative
    // numbers and `-inf` into parameters. A prefix of ':' is shadowed by the
    // earlier keyword stage. Consumers must choose a prefix that does not
    // collide with the spellings they still want classified as numbers.
    if let Some(prefix) = dialect.parameter_prefix
        && let Some(rest) = text.strip_prefix(prefix)
        && !rest.is_empty()
    {
        return TokenKind::Parameter(text.to_string());
    }
    if dialect.value_words.contains(&text) {
        return TokenKind::Word(text.to_string());
    }
    if let Some(n) = try_lex_integer(text) {
        return TokenKind::Integer(n);
    }
    if dialect.enable_floats
        && let Some(f) = try_lex_float(text)
    {
        return TokenKind::Float(f);
    }
    TokenKind::Symbol(text.to_string())
}
