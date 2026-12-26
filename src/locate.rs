use crate::ast::{AtomKind, Expr, Node};

/// Return the path from the root to the innermost node whose span contains `byte`.
/// The span is end-inclusive: a cursor positioned right after the last character of an
/// atom still resolves to that atom. For a byte that falls between top-level forms (i.e.
/// inside no node span), the returned vector is empty.
pub fn node_at<'a>(nodes: &'a [Node], byte: u32) -> Vec<&'a Node> {
    let mut path = Vec::new();
    let mut current: &'a [Node] = nodes;
    loop {
        let mut found = None;
        for node in current {
            if node.span.start.byte <= byte && byte <= node.span.end.byte {
                found = Some(node);
                break;
            }
        }
        match found {
            Some(node) => {
                path.push(node);
                match &node.expr {
                    Expr::List(_, children) => current = children,
                    Expr::Atom(_) => break,
                    Expr::Error(_) => break,
                }
            }
            None => break,
        }
    }
    path
}

/// Return the innermost atom or `Expr::Error` leaf containing `byte`,
/// end-inclusive. Descends lists; returns `None` for a byte outside all leaves.
pub fn atom_at(nodes: &[Node], byte: u32) -> Option<&Node> {
    let mut current = nodes;
    loop {
        let node = current
            .iter()
            .find(|node| node.span.start.byte <= byte && byte <= node.span.end.byte)?;
        match &node.expr {
            Expr::List(_, children) => current = children,
            Expr::Atom(_) | Expr::Error(_) => return Some(node),
        }
    }
}

/// Whether `byte` lies inside a string atom, end-inclusive.
///
/// Because [`atom_at`] is end-inclusive, the byte immediately after the
/// closing quote still resolves to the string atom and therefore returns
/// `true`. Callers that need strict interior positions should compare
/// against the atom span themselves.
pub fn in_string_at(nodes: &[Node], byte: u32) -> bool {
    matches!(
        atom_at(nodes, byte).map(|n| &n.expr),
        Some(Expr::Atom(AtomKind::String(_)))
    )
}
