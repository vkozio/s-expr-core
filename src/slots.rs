//! Option/slot views over list nodes.
//!
//! `Slots` is a non-owning view over a list's children. It replaces ad-hoc
//! `:keyword value` loops with one policy in [`Slots::options`].

use crate::ast::{Expr, Node};
use crate::error::{ParseError, ParseErrorCode};

/// A view over the children of a list node.
#[derive(Debug, Clone, Copy)]
pub struct Slots<'a> {
    children: &'a [Node],
}

impl<'a> Slots<'a> {
    /// View all children of `node` if it is a list, else `None`.
    pub fn of(node: &'a Node) -> Option<Self> {
        node.as_list().map(|children| Self { children })
    }

    /// View children of `node` starting at index `from` (used for tail scans).
    /// Returns `None` if `node` is not a list or `from > len`.
    pub fn suffix(node: &'a Node, from: usize) -> Option<Self> {
        let children = node.as_list()?;
        Some(Self {
            children: children.get(from..)?,
        })
    }

    /// Number of slots.
    pub fn len(&self) -> usize {
        self.children.len()
    }

    /// Whether there are no slots.
    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }

    /// Slot at `i`, if any.
    pub fn get(&self, i: usize) -> Option<&'a Node> {
        self.children.get(i)
    }

    /// Alias for [`Slots::get`].
    pub fn positional(&self, i: usize) -> Option<&'a Node> {
        self.get(i)
    }

    /// Whether a `:name` keyword appears among the slots.
    ///
    /// This is a flat scan over every child, so a keyword that is itself the
    /// value of an earlier option also matches. It answers "does this keyword
    /// token occur", not "is `name` a present option".
    pub fn has(&self, name: &str) -> bool {
        self.slot_index(name).is_some()
    }

    /// Return the value node following `:name`, if the keyword is present and
    /// has a following node.
    ///
    /// Flat scan: the keyword is found by token equality and its immediate
    /// next sibling is returned, even if that sibling is itself a keyword.
    pub fn named(&self, name: &str) -> Option<&'a Node> {
        let i = self.slot_index(name)?;
        self.children.get(i + 1)
    }

    /// Scan option pairs from index 0 with one uniform policy.
    ///
    /// `allowed` lists keywords that take a following value node; `flags`
    /// lists bare keywords. A flag entry's returned value is the keyword node
    /// itself (documented so consumers can distinguish it from a value node).
    ///
    /// Keyword sets are treated as disjoint: if a name appears in both
    /// `allowed` and `flags`, the `flags` classification wins and the keyword
    /// is parsed as a bare flag. Consumers must not list a name in both.
    ///
    /// A bare keyword listed in `allowed` but not `flags` is
    /// [`ParseErrorCode::MissingOptionValue`]. Duplicate names (including a
    /// repeated flag) are [`ParseErrorCode::DuplicateOption`] with the second
    /// keyword's span. A non-keyword at a pair start is
    /// [`ParseErrorCode::OddArguments`] with that node's span; an unknown
    /// keyword is [`ParseErrorCode::UnknownOption`] with the keyword's span.
    ///
    /// This is a flat syntactic scan: it does not understand that a value may
    /// itself be a keyword, so `(m :a :b :c 1)` treats `:b` as the value of
    /// `:a`. Consumers with keyword-shaped values should use a dedicated
    /// sub-list rather than a bare keyword.
    pub fn options(
        &self,
        allowed: &[&str],
        flags: &[&str],
    ) -> Result<Vec<(&'a str, &'a Node)>, ParseError> {
        let mut out = Vec::new();
        let mut seen: Vec<&'a str> = Vec::new();
        let mut i = 0;
        while i < self.children.len() {
            let node = &self.children[i];
            let Some(kw) = node.as_keyword() else {
                return Err(ParseError::new(
                    ParseErrorCode::OddArguments,
                    format!("expected option keyword, found `{}`", slice_of(node)),
                    node.span,
                ));
            };
            if !allowed.contains(&kw) && !flags.contains(&kw) {
                return Err(ParseError::new(
                    ParseErrorCode::UnknownOption,
                    format!("unknown option `:{kw}`"),
                    node.span,
                ));
            }
            if seen.contains(&kw) {
                return Err(ParseError::new(
                    ParseErrorCode::DuplicateOption,
                    format!("duplicate option `:{kw}`"),
                    node.span,
                ));
            }
            seen.push(kw);
            if flags.contains(&kw) {
                out.push((kw, node));
                i += 1;
            } else {
                let Some(val) = self.children.get(i + 1) else {
                    return Err(ParseError::new(
                        ParseErrorCode::MissingOptionValue,
                        format!("missing value for option `:{kw}`"),
                        node.span,
                    ));
                };
                out.push((kw, val));
                i += 2;
            }
        }
        Ok(out)
    }

    fn slot_index(&self, name: &str) -> Option<usize> {
        self.children
            .iter()
            .position(|n| n.as_keyword() == Some(name))
    }
}

fn slice_of(node: &Node) -> &str {
    match &node.expr {
        Expr::Atom(crate::AtomKind::Symbol(s))
        | Expr::Atom(crate::AtomKind::Keyword(s))
        | Expr::Atom(crate::AtomKind::String(s))
        | Expr::Atom(crate::AtomKind::Parameter(s))
        | Expr::Atom(crate::AtomKind::Word(s)) => s,
        Expr::Atom(crate::AtomKind::Integer(_))
        | Expr::Atom(crate::AtomKind::Unsigned(_))
        | Expr::Atom(crate::AtomKind::Float(_))
        | Expr::Atom(crate::AtomKind::Boolean(_)) => "value",
        Expr::List(..) => "list",
        Expr::Error(_) => "error",
    }
}
