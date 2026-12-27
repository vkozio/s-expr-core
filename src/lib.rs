mod ast;
mod dialect;
mod error;
mod format;
mod iter;
#[cfg(feature = "json")]
mod json;
mod lexer;
mod limits;
mod line_index;
mod locate;
mod parser;
mod pretty;
mod recover;
mod slots;
mod span;
mod trivia;

#[cfg(test)]
mod tests;

pub use crate::ast::{AtomKind, BracketKind, Expr, Node};
pub use crate::dialect::DialectConfig;
pub use crate::error::{ErrorDetails, LimitKind, ParseError, ParseErrorCode};
pub use crate::format::{
    BreakRule, Classes, ClauseBody, FormatConfig, HeaderRange, LangTables, LayoutCtx, LayoutHooks,
    LineEnding, MissingOrder, MissingPlacement, ModifierLayout, OrderSpec, OrderingRules,
    ValueBreak, ValueContextRule, ValueLayout, format_lossless, format_lossless_with,
    order_entries,
};
pub use crate::iter::{AtomIter, ExprIter};
#[cfg(feature = "json")]
pub use crate::json::{JsonError, expr_to_value, node_to_value, value_to_expr, value_to_node};
pub use crate::limits::Limits;
pub use crate::line_index::LineIndex;
pub use crate::locate::{atom_at, in_string_at, node_at};
pub use crate::parser::{parse, parse_with_dialect, parse_with_limit, parse_with_trivia};
pub use crate::pretty::{escape_string, pretty_print, pretty_print_with_comments};
pub use crate::recover::{Recovered, parse_recovering};
pub use crate::slots::Slots;
pub use crate::span::{Position, Span};
pub use crate::trivia::{Comment, CommentKind};
