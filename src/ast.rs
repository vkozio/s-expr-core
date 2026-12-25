use crate::span::Span;

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub enum AtomKind {
    Symbol(String),
    String(String),
    Integer(i64),
    Float(f64),
    Boolean(bool),
    Keyword(String),
}

/// Delimiter kind of a list node.
///
/// The kind is syntax only. It carries no semantics. Consumers assign
/// meaning to each kind in their own dialect.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BracketKind {
    /// `( ... )`. The default kind.
    #[default]
    Paren,
    /// `[ ... ]`.
    Square,
    /// `{ ... }`.
    Brace,
}

impl BracketKind {
    /// The opening delimiter character.
    pub const fn open_char(self) -> char {
        match self {
            BracketKind::Paren => '(',
            BracketKind::Square => '[',
            BracketKind::Brace => '{',
        }
    }

    /// The closing delimiter character.
    pub const fn close_char(self) -> char {
        match self {
            BracketKind::Paren => ')',
            BracketKind::Square => ']',
            BracketKind::Brace => '}',
        }
    }

    /// The kind for an opening delimiter character, if any.
    pub const fn from_open_char(ch: char) -> Option<Self> {
        match ch {
            '(' => Some(BracketKind::Paren),
            '[' => Some(BracketKind::Square),
            '{' => Some(BracketKind::Brace),
            _ => None,
        }
    }

    /// The kind for a closing delimiter character, if any.
    pub const fn from_close_char(ch: char) -> Option<Self> {
        match ch {
            ')' => Some(BracketKind::Paren),
            ']' => Some(BracketKind::Square),
            '}' => Some(BracketKind::Brace),
            _ => None,
        }
    }
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    List(BracketKind, Vec<Node>),
    Atom(AtomKind),
    /// Raw text of an unparseable piece (produced only by recovering parsing).
    Error(String),
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub expr: Expr,
    pub span: Span,
}

impl Node {
    pub fn list(children: Vec<Node>, span: Span) -> Self {
        Self::list_with(BracketKind::Paren, children, span)
    }

    /// Build a list node with an explicit bracket kind.
    pub fn list_with(kind: BracketKind, children: Vec<Node>, span: Span) -> Self {
        Node {
            expr: Expr::List(kind, children),
            span,
        }
    }

    pub fn atom(kind: AtomKind, span: Span) -> Self {
        Node {
            expr: Expr::Atom(kind),
            span,
        }
    }

    /// The children if this node is a list, else `None`.
    pub fn as_list(&self) -> Option<&[Node]> {
        match &self.expr {
            Expr::List(_, children) => Some(children),
            _ => None,
        }
    }

    /// The bracket kind if this node is a list, else `None`.
    pub const fn kind(&self) -> Option<BracketKind> {
        match &self.expr {
            Expr::List(kind, _) => Some(*kind),
            _ => None,
        }
    }

    /// Whether this node is a list.
    pub fn is_list(&self) -> bool {
        self.as_list().is_some()
    }

    /// The symbol text if this node is a symbol atom, else `None`.
    pub fn as_symbol(&self) -> Option<&str> {
        match &self.expr {
            Expr::Atom(AtomKind::Symbol(s)) => Some(s),
            _ => None,
        }
    }

    /// The keyword text (without the leading `:`) if this node is a keyword
    /// atom, else `None`.
    pub fn as_keyword(&self) -> Option<&str> {
        match &self.expr {
            Expr::Atom(AtomKind::Keyword(k)) => Some(k),
            _ => None,
        }
    }

    /// The string contents if this node is a string atom, else `None`.
    pub fn as_string(&self) -> Option<&str> {
        match &self.expr {
            Expr::Atom(AtomKind::String(s)) => Some(s),
            _ => None,
        }
    }

    /// The value if this node is an integer atom, else `None`.
    pub const fn as_integer(&self) -> Option<i64> {
        match &self.expr {
            Expr::Atom(AtomKind::Integer(n)) => Some(*n),
            _ => None,
        }
    }

    /// The value if this node is a float atom, else `None`.
    pub const fn as_float(&self) -> Option<f64> {
        match &self.expr {
            Expr::Atom(AtomKind::Float(f)) => Some(*f),
            _ => None,
        }
    }

    /// The value if this node is a boolean atom, else `None`.
    pub const fn as_bool(&self) -> Option<bool> {
        match &self.expr {
            Expr::Atom(AtomKind::Boolean(b)) => Some(*b),
            _ => None,
        }
    }
}
