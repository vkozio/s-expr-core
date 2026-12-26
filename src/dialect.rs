use crate::ast::BracketKind;
use crate::limits::Limits;

/// Opening delimiter of a block comment.
pub const BLOCK_COMMENT_OPEN: &str = "#|";
/// Closing delimiter of a block comment.
pub const BLOCK_COMMENT_CLOSE: &str = "|#";

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone)]
pub struct DialectConfig {
    /// Whether line comments are enabled.
    pub enable_comments: bool,
    /// Single-character prefix that starts a comment (default: ';').
    pub comment_prefix: char,
    /// Whether nesting block comments `#| … |#` are enabled.
    pub enable_block_comments: bool,
    /// Whether booleans like `true` / `false` are recognized as a distinct atom kind.
    pub enable_booleans: bool,
    /// Whether floating-point literals like `1.5` are recognized as a distinct atom kind.
    pub enable_floats: bool,
    /// Whether keywords like `:foo` are recognized as a distinct atom kind.
    pub enable_keywords: bool,
    /// Whether square brackets `[ ... ]` act as list delimiters.
    /// Disabled by default: `[` and `]` stay ordinary symbol characters.
    pub enable_square_brackets: bool,
    /// Whether braces `{ ... }` act as list delimiters.
    /// Disabled by default: `{` and `}` stay ordinary symbol characters.
    pub enable_brace_brackets: bool,
    /// Opt-in: recognize `<digits>u` as `AtomKind::Unsigned(u64)`.
    /// Overflow or a sign falls through to `Symbol`. Disabled by default.
    pub uint_suffix: bool,
    /// Opt-in: recognize `-?(0x<hex>|0b<bin>)` as `AtomKind::Integer`.
    /// Negative magnitude equal to `2^63` yields `i64::MIN`; any other
    /// overflow falls through to `Symbol`. Disabled by default.
    pub radix_integers: bool,
    /// Opt-in: recognize `nan`, `inf`, `-inf` as `AtomKind::Float`
    /// (non-finite values). This is an independent mode: it applies even when
    /// `enable_floats` is `false`, because enabling the word set is itself the
    /// decision to accept these spellings. Disabled by default.
    pub float_words: bool,
    /// Opt-in: `<prefix>name` becomes `AtomKind::Parameter(String)` storing the
    /// full text including the prefix, so printing is dialect-agnostic.
    /// Disabled (`None`) by default.
    ///
    /// Classification order makes the prefix shadow later stages: a prefix
    /// that is also a numeric sign (`-`) captures negative numbers and
    /// `-inf` as parameters; a prefix of `:` is shadowed by keyword
    /// recognition. Choose a prefix that does not collide with spellings the
    /// consumer still wants classified as numbers or keywords.
    pub parameter_prefix: Option<char>,
    /// Opt-in: exact symbol text in this list becomes `AtomKind::Word(String)`.
    /// Empty by default. This is a static consumer-provided table and is not
    /// serde-deserializable, so it is skipped (and defaults to empty) under serde.
    #[cfg_attr(feature = "serde", serde(skip, default = "empty_value_words"))]
    pub value_words: &'static [&'static str],
    /// Resource limits for parsing; see Limits for details.
    pub limits: Limits,
}

impl DialectConfig {
    /// Default dialect matching the contract examples.
    pub fn default_dialect() -> Self {
        Self {
            enable_comments: true,
            comment_prefix: ';',
            enable_block_comments: true,
            enable_booleans: true,
            enable_floats: true,
            enable_keywords: true,
            enable_square_brackets: false,
            enable_brace_brackets: false,
            uint_suffix: false,
            radix_integers: false,
            float_words: false,
            parameter_prefix: None,
            value_words: &[],
            limits: Limits::default(),
        }
    }

    /// Fixed atom classification order:
    /// string → boolean → keyword → unsigned → radix → float words →
    /// parameter → value word → integer → float → symbol.
    /// Unclassifiable or overflowing text always falls through to `Symbol`;
    /// the lexer never errors on atom text.
    pub const fn classification_order() -> &'static [&'static str] {
        &[
            "string",
            "boolean",
            "keyword",
            "unsigned",
            "radix",
            "float_words",
            "parameter",
            "value_word",
            "integer",
            "float",
            "symbol",
        ]
    }

    /// Whether lists with the given bracket kind parse as lists.
    /// Parentheses always parse as lists. Square brackets and braces
    /// parse as lists only when the matching flag is set.
    pub const fn bracket_enabled(&self, kind: BracketKind) -> bool {
        match kind {
            BracketKind::Paren => true,
            BracketKind::Square => self.enable_square_brackets,
            BracketKind::Brace => self.enable_brace_brackets,
        }
    }
}

impl Default for DialectConfig {
    fn default() -> Self {
        Self::default_dialect()
    }
}

/// Serde default for the skipped `value_words` table: an empty static slice.
#[cfg(feature = "serde")]
const fn empty_value_words() -> &'static [&'static str] {
    &[]
}
