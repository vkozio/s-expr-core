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
            limits: Limits::default(),
        }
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
