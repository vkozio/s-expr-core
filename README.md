# s-expr-core

Small Rust library for parsing, normalizing, and pretty-printing S-expressions with spans and structured errors. For query engines, compilers, and S-expression tooling.

## Usage

**Git dependency:**

```toml
[dependencies]
s-expr-core = { git = "https://github.com/vkozio/s-expr-core.git", branch = "main" }
```

**crates.io (when published):**

```toml
[dependencies]
s-expr-core = "0.1"
```

## **API:**

Types `Span`, `Position`, `AtomKind`, `BracketKind`, `Expr`, `Node`, `DialectConfig`, `Limits`, `ParseError`, `ParseErrorCode`, `ErrorDetails`, `Slots`, `Classes`, `OrderingRules`, `LangTables`, `FormatConfig`, `LineEnding`.

Functions: `parse`, `parse_with_dialect`, `parse_with_limit`, `parse_with_trivia`, `parse_recovering`, `pretty_print`, `pretty_print_with_comments`, `node_at`, `atom_at`, `in_string_at`, `format_lossless`, `format_lossless_with`, `escape_string`.

Iterators: `ExprIter`, `AtomIter`.

Helpers: `LineIndex`, `Recovered`.

See [CONTRACT.md](CONTRACT.md) for the full contract and grammar.

**Dialect atom modes (0.6.0, all default-off).** `DialectConfig` gains opt-in classification that never changes the default dialect or its grammar:

- `uint_suffix` — `<digits>u` becomes `AtomKind::Unsigned(u64)`; overflow or a sign falls through to `Symbol`.
- `radix_integers` — `-?(0x…|0b…)` becomes `AtomKind::Integer`; `-0x8000…0000` is `i64::MIN`; other overflow falls through to `Symbol`.
- `float_words` — `nan`, `inf`, `-inf` become `AtomKind::Float`.
- `parameter_prefix` — `Option<char>`; `<prefix>name` becomes `AtomKind::Parameter(String)` storing the full text including the prefix.
- `value_words` — `&'static [&'static str]`; exact symbol text becomes `AtomKind::Word(String)`. This static table is skipped under serde.

Classification order is fixed: string → boolean → keyword → unsigned → radix → float words → parameter → value word → integer → float → symbol. The strict lexer and the recovering scanner share one classifier, so both classify identically. The lexer never errors on atom text; unclassifiable or overflowing text is a `Symbol`.

`Node` gains `as_unsigned`, `as_parameter`, `as_word`, plus fallible `expect_symbol`, `expect_keyword`, `expect_string`, `expect_integer` that return `ParseError` with code `InvalidAtom` and the node span.

**Slots.** `Slots::of(node)` and `Slots::suffix(node, from)` give a non-owning view over list children. Methods: `len`, `is_empty`, `get`, `positional`, `has`, `named`, and `options(allowed, flags)`. `options` scans `:keyword value` pairs and bare flags with one policy, returning `UnknownOption`, `DuplicateOption` (also for a repeated flag), `MissingOptionValue`, or `OddArguments`, each with the relevant keyword node span. A flag entry's value is the keyword node itself.

**Cursor.** `atom_at(nodes, byte)` returns the innermost atom or `Expr::Error` leaf containing the byte (end-inclusive); `in_string_at(nodes, byte)` reports whether the byte is inside a string atom. `LineIndex` is the only byte ↔ (line, UTF-16 col) conversion; `offset` clamps instead of wrapping.

**Diagnostic codes.** `ParseErrorCode::name()` returns a stable snake_case string for every variant: `unexpected_eof`, `unbalanced_paren`, `unterminated_string`, `unterminated_block_comment`, `invalid_atom`, `limit_exceeded`, `unknown_option`, `duplicate_option`, `missing_option_value`, `odd_arguments`. Codes are additive; renaming is a major event.

**Lossless formatter.** `format_lossless_with(source, dialect, config, tables)` recovers the parse, preserves comments and `Expr::Error` source text by default, and applies consumer keyword classes (`Classes`), per-head option ordering and import sorting (`OrderingRules`), plus data-driven layout hints (`LangTables::force_break_heads`, `tight_groups`). The generic core carries no language vocabulary: flags, variadic options, pair-list keywords, forced-break heads, tight blank-line groups and option order are all consumer data. When options are reordered, interleaved comments are re-attached to their option by source span and move with it; reordering is not skipped because a comment is present. Lists render flat when they fit `FormatConfig::max_width` and break onto indented lines otherwise; `indent_width`, `final_newline`, `trim_trailing_whitespace`, `collapse_blank_lines`, `trim_file_blank_lines`, `tight_adjacent_groups` and `line_ending` are all honored. Line-ending conversion (`LineEnding::CrLf`) is an explicit opt-in because it can also rewrite multi-line string/comment/error spans. Set `FormatConfig::strict_errors = true` to get `None` when the recovered tree has any error; the default is lossless. `format_lossless(source)` uses the default dialect, config, and empty tables.

**Bracket lists.** A list node stores a `BracketKind` (`Paren`, `Square`, `Brace`). The printer emits the matching delimiters. The default dialect accepts only `(...)`. It lexes `[`, `]`, `{`, `}` as ordinary symbol text. That matches v0.4.1 behavior. Set `DialectConfig::enable_square_brackets` or `enable_brace_brackets` to parse `[...]` or `{...}` as lists. The two kinds are independent. A mismatched closer fails with `UnbalancedParen`. The error names the expected closer and the found character. Consumers assign meaning to each kind. The parser assigns none. The generic formatter has one vocabulary-free layout rule for square lists: in a write head (`Classes::write_forms`), two or more square children after the header are bulk tuple rows and print one per line, each row rendered flat and never wrapped; a single square row stays inline, and a square list used as an ordinary option value keeps generic list rules. Mixed rows and named pairs are invalid parser input, but formatting stays lossless: every child prints in source order, none dropped or reordered.

```rust
let mut dialect = s_expr_core::DialectConfig::default();
dialect.enable_square_brackets = true;
dialect.enable_brace_brackets = true;
let nodes = s_expr_core::parse_with_dialect("(a [b] {c})", &dialect).expect("parse ok");
assert_eq!(s_expr_core::pretty_print(&nodes), "(a [b] {c})");
assert_eq!(nodes[0].as_list().unwrap()[1].kind(), Some(s_expr_core::BracketKind::Square));
```

**Changelog:** v0.9.0 adds bulk write rows, unbreakable clean write data, flat option sorting and author-break preservation. (1) Flat forms now render options in configured `OrderSpec` order (A7): the flat branch builds and sorts entries like the multiline path, then joins them on one line; if the result exceeds the current line width it falls through to the existing multiline renderer. Write heads never sort their pairs (A6): the sorted-flat renderer declines write forms, so write pair order is source order. (2) Clean write data (a `Classes::write_forms` head with no consumer-marked explicit body) never breaks by width, trailing comment length, option count, child count or descendant structure (A4, A5); the flat width gate is skipped for it. A line/full-line comment that has form content after it still takes the multiline entry path, because a `;` comment runs to end-of-line and collapsing the form flat would swallow following tokens; a value the author already broke keeps its own vertical rendering. (3) Bulk rows (A2, A3): in a write head, two or more square-bracket children after the `(verb relation)` header print one row per indented line via flat row rendering, and a row is never wrapped however long; named entries after the rows print in source order. Mixed square rows and named pairs are invalid input but remain lossless. Recognition is restricted to write heads; a square list as a plain value keeps generic list rules. (4) Author line breaks between options are preserved for non-write declarative forms (A8): heads with an `OrderSpec`, body-clause heads and forced-break heads stay multiline once the author broke the header/options across lines; write data is exempt and collapses flat. Neutral fixtures cover flat sorting on/off, long write flat, inline and full-line write comments, bulk 0/1/2/3 rows, long unbroken rows, mixed rows+pairs losslessness, plain square values, author-broken options and long comments; every fixture is byte-stable on a second format pass. v0.8.4 completes the value-list layout strategy instead of leaving preserve-lines as a decision-only stub. Anonymous option value lists (`:columns ((a int) (b int))`) now use a composable one-item-per-line renderer (`print_value_vertical`) when the value has an author line break or a line comment: the opening bracket stays after the key, each child prints on its own indented line with its trailing comment attached, and the closing bracket aligns at the option depth. Named forms keep the header/entry strategy. The trigger is idempotent because vertical output preserves the inter-child breaks. Short flat values still stay inline (child count alone never breaks). Neutral tests cover flat-fit, preserve-break idempotence, and trailing-comment attachment. v0.8.3 fixes an idempotence regression in v0.8.2: a physical source line break inside a nested value list was used as a break trigger, but the generic value renderer could collapse that break, lose the trigger on the next pass, and then collapse the whole form (multi-line parent with a flat value, then one line). Preserve-lines without a comment is no longer a break trigger until the vertical per-child value renderer exists; a line comment inside a value list remains a stable, idempotent trigger. `FitOrPreserveLines` is therefore count-free width/comment breaking for now. v0.8.2 decouples ordering from forced layout: an order row sorts options but no longer breaks a short form onto multiple lines. Adds `ValueBreak::FitOrPreserveLines` (break a value list on width overflow, a line comment, or an existing source line break; otherwise keep it flat) and `LangTables::body_clause_heads` for rule/query-like bodies where more than one positional clause flows one per line while a single short clause may hang. Write forms stay compact unless a `LayoutHooks::write_body_clause` hook explicitly returns `ClauseBody::Body`; the generic `Generic`/`is_body_atom` guess no longer forces a break, so mass-insert option/value pairs stay inline. Note: the vertical per-child rendering of a `FitOrPreserveLines` nested value list is printer-sink work; the break decision and data model are in place. v0.8.1 makes `OrderingRules::order_for` prefer an exact head match over a `"*"` wildcard row, and adds neutral engine tests for empty/single slices, all-unnamed input, head placement with the unnamed tail class, alphabetic missing order, preserve anchors (leading, trailing, between known), preserve ignoring alphabetic, stable missing order, and the deprecated bridge. v0.8.0 adds declarative ordering and composable layout (ADR 0003). `OrderingRules.orders` maps a head to an `OrderSpec { known, placement, missing_order }`: rank-map ordering with explicit `MissingPlacement` (`Tail`, `Head`, `Preserve`) and `MissingOrder` (`Source`, `Alphabetic`). Unnamed entries (body atoms, tags) always stay last in source order and never sort. The pure `order_entries` engine powers option and import sorting; the deprecated `option_order` slice is bridged to a tail/source spec for one minor release. `ValueContextRule` gains a `ValueLayout` (`Entries`, `Items`, `Pairs`) with `ValueContextRule::new(...).with_layout(...)`, and `LayoutHooks::modifier_layout` returns `ModifierLayout::Default`, `Auto { modifier_count }`, or `BreakBeforeHeader { modifier_count }`, applied before `header_range`. v0.7.1 replaces the experimental write-body atom hook with `LayoutHooks::write_body_clause(write_head, clause_head) -> ClauseBody`, returning `Body`, `NotBody`, or `Generic`. The clause head is the head symbol of a child list (or the atom text for a bare atom); `NotBody` suppresses the generic structural guess for that clause. v0.7.0 extends the lossless formatter with additive, vocabulary-free layout configuration. `LangTables` gains `value_contexts` (`(parent_head, keyword)` break rules with `"*"` wildcards and `ValueBreak` policies), `header_binding_atoms`, `break_if_children_above`, and `break_if_keyword_options_at_least`. The optional `LayoutHooks` trait object adds `header_range`, `break_decision`, and write-body detection (finalized as `write_body_clause` in v0.7.1); `BreakRule` is `Auto`/`ForceMultiLine`/`ForceFlat`. `None` hooks and empty tables reproduce the v0.6.0 output. Existing `format_lossless`/`format_lossless_with` signatures are unchanged.

v0.6.0 adds the opt-in dialect atom modes (`Unsigned`, `Parameter`, `Word`), shared lexer/recover classification, `Slots`, cursor `atom_at`/`in_string_at`, `ParseErrorCode::name()` plus the four slot error variants, fallible `Node::expect_*` accessors, and the table-driven lossless formatter. Breaking/upgrade notes:

- `AtomKind` gains `Unsigned`, `Parameter`, `Word`; exhaustive matches need new arms.
- `ParseErrorCode` gains `UnknownOption`, `DuplicateOption`, `MissingOptionValue`, `OddArguments`. It is not `#[non_exhaustive]`, so exhaustive matches over `ParseErrorCode` also need arms (or a wildcard).
- The crate moves to Rust edition 2024; the minimum supported Rust version is 1.85.
- Canonical printing of a hand-built non-finite float atom uses the words `nan`/`inf`/`-inf` (previously `NaN` for `f64::NAN`). Parsed output is unchanged; this only affects the printer's spelling of those values.

v0.5.0 adds `BracketKind` and the two opt-in bracket flags above. `Expr::List` changes from `List(Vec<Node>)` to `List(BracketKind, Vec<Node>)`. Update direct constructors and matches. Use `Node::list` for paren lists and `Node::list_with` for other kinds. v0.2.0 adds the `AtomKind::Float` atom (lexed from literals like `1.5`, `-0.25`, `1e9`, `2.5E-3`; gated by `DialectConfig::enable_floats`, default on), plus `node_at` and `LineIndex`.

## Example

```rust
use s_expr_core::{parse, pretty_print, AtomKind, ExprIter};

let nodes = parse("(foo 1 (true :kw))").expect("parse ok");
println!("{}", pretty_print(&nodes));

for atom in ExprIter::new(&nodes).flat_map(|n| match &n.expr {
    s_expr_core::Expr::Atom(a) => Some(a),
    _ => None,
}) {
    if let AtomKind::Symbol(s) = atom { println!("{s}"); }
}
```

Errors: `ParseError` has `code` (`ParseErrorCode`), `message`, `span`, and optional `details`. Handle `UnbalancedParen`, `UnterminatedString`, `InvalidAtom`, `LimitExceeded(_)`, `UnexpectedEof`.

## Development

- **Check:** `cargo fmt --all` then `cargo clippy --all-targets --all-features -- -D warnings` then `cargo test --all`
- **Coverage:** `cargo install cargo-llvm-cov` then `cargo llvm-cov --all-features --workspace` (CI: soft 75% threshold)
- **Fuzz:** `cargo fuzz run fuzz_parse_never_panics`, `cargo fuzz run fuzz_roundtrip` (targets in `fuzz/`)
- **Bench:** `cargo bench --bench parse_pretty`

Optional npm scripts (from repo root): `check:rust`, `cov:rust`, `bench:rust` — see `package.json`.

## License

Apache-2.0
