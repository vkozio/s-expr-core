use crate::ast::{AtomKind, Expr, Node};
use crate::trivia::{Comment, CommentKind};

/// Canonical pretty-printer for S-expression trees.
///
/// The formatting strategy is intentionally simple and deterministic:
/// - Top-level forms are separated by a single newline.
/// - Lists are printed as `(elem1 elem2 ...)` without extra newlines.
/// - Strings use double quotes with standard escape sequences.
pub fn pretty_print(nodes: &[Node]) -> String {
    let mut out = String::new();
    for (i, node) in nodes.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        fmt_expr(&node.expr, &mut out);
    }
    out
}

fn fmt_expr(expr: &Expr, out: &mut String) {
    match expr {
        Expr::Atom(atom) => fmt_atom(atom, out),
        Expr::List(kind, children) => {
            out.push(kind.open_char());
            for (i, child) in children.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                fmt_expr(&child.expr, out);
            }
            out.push(kind.close_char());
        }
        Expr::Error(text) => out.push_str(text),
    }
}

/// Escape `s` as the contents of a double-quoted string literal in the
/// s-expr dialect: `"` → `\"`, `\` → `\\`, `\n`/`\r`/`\t` → backslash
/// escapes. The surrounding quotes are not included.
pub fn escape_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn fmt_atom(atom: &AtomKind, out: &mut String) {
    match atom {
        AtomKind::Symbol(s) => out.push_str(s),
        AtomKind::String(s) => {
            out.push('"');
            out.push_str(&escape_string(s));
            out.push('"');
        }
        AtomKind::Integer(i) => {
            out.push_str(&i.to_string());
        }
        AtomKind::Unsigned(n) => {
            out.push_str(&n.to_string());
            out.push('u');
        }
        AtomKind::Float(f) => {
            if f.is_nan() {
                out.push_str("nan");
            } else if f.is_infinite() {
                out.push_str(if f.is_sign_negative() { "-inf" } else { "inf" });
            } else {
                let s = f.to_string();
                out.push_str(&s);
                // Ensure the printed form reads back as a float (always a '.' or exponent).
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    out.push_str(".0");
                }
            }
        }
        AtomKind::Boolean(b) => {
            out.push_str(if *b { "true" } else { "false" });
        }
        AtomKind::Keyword(k) => {
            out.push(':');
            out.push_str(k);
        }
        AtomKind::Parameter(p) | AtomKind::Word(p) => out.push_str(p),
    }
}

/// Pretty-print the tree with comment trivia interleaved.
///
/// When `comments` is empty this returns exactly what [`pretty_print`] returns.
/// Otherwise each comment is emitted on its own line, using `;`, before the node
/// that follows it in the source at that node's indentation. Comments after the
/// last element of a list stay inside the list before its closing delimiter;
/// comments after the last top-level node are emitted at the end. A comment
/// that originally shared a line with a node may move to its own line.
pub fn pretty_print_with_comments(nodes: &[Node], comments: &[Comment]) -> String {
    if comments.is_empty() {
        return pretty_print(nodes);
    }
    let mut comments: Vec<Comment> = comments.to_vec();
    comments.sort_by_key(|c| (c.span.start.byte, c.span.start.line, c.span.start.column));
    let mut cursor = 0usize;
    let mut lines: Vec<String> = Vec::new();
    for node in nodes {
        fmt_node(node, &comments, &mut cursor, 0, &mut lines);
    }
    while cursor < comments.len() {
        lines.push(comment_str("", &comments[cursor]));
        cursor += 1;
    }
    lines.join("\n")
}

fn comment_str(indent: &str, c: &Comment) -> String {
    match c.kind {
        CommentKind::Line => format!("{indent};{}", c.text),
        CommentKind::Block => format!("{indent}#|{}|#", c.text),
    }
}

fn fmt_node(
    node: &Node,
    comments: &[Comment],
    cursor: &mut usize,
    depth: usize,
    lines: &mut Vec<String>,
) {
    let indent = indent_str(depth);
    while *cursor < comments.len() && comments[*cursor].span.end.byte <= node.span.start.byte {
        lines.push(comment_str(&indent, &comments[*cursor]));
        *cursor += 1;
    }
    let inner_comment =
        *cursor < comments.len() && comments[*cursor].span.start.byte < node.span.end.byte;
    let (kind, children) = match &node.expr {
        Expr::List(kind, children) if inner_comment => (*kind, children),
        // No comment inside: the same text as `pretty_print`.
        expr => {
            let mut s = String::new();
            fmt_expr(expr, &mut s);
            lines.push(format!("{indent}{s}"));
            return;
        }
    };
    // A list with comments inside breaks: its leading atoms stay on the opening
    // line until the first comment, then one element per line, with the closing
    // delimiter at the end of the last element's line.
    let mut rest = &children[..];
    let mut open = format!("{indent}{}", kind.open_char());
    while let Some(first) = rest.first() {
        let comment_before = comments[*cursor].span.end.byte <= first.span.start.byte;
        if !matches!(first.expr, Expr::Atom(_)) || comment_before {
            break;
        }
        if rest.len() < children.len() {
            open.push(' ');
        }
        fmt_expr(&first.expr, &mut open);
        rest = &rest[1..];
    }
    lines.push(open);
    for child in rest {
        fmt_node(child, comments, cursor, depth + 1, lines);
    }
    let mut last_is_comment = false;
    while *cursor < comments.len() && comments[*cursor].span.start.byte < node.span.end.byte {
        lines.push(comment_str(&indent_str(depth + 1), &comments[*cursor]));
        *cursor += 1;
        last_is_comment = true;
    }
    if last_is_comment {
        lines.push(format!("{indent}{}", kind.close_char()));
    } else if let Some(last) = lines.last_mut() {
        last.push(kind.close_char());
    }
}

fn indent_str(depth: usize) -> String {
    "  ".repeat(depth)
}
