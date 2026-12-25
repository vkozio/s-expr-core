# s-expr-core

Small Rust library for parsing, normalizing, and pretty-printing S-expressions with
spans and structured errors. For query engines, compilers, and S-expression tooling.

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

Types `Span`, `Position`, `AtomKind`, `BracketKind`, `Expr`, `Node`, `DialectConfig`, `Limits`,
`ParseError`, `ParseErrorCode`, `ErrorDetails`.

Functions: `parse`, `parse_with_dialect`, `parse_with_limit`, `pretty_print`, `node_at`.

Iterators: `ExprIter`, `AtomIter`.

Helpers: `LineIndex`.

See [CONTRACT.md](CONTRACT.md) for the full contract and grammar.

**Bracket lists.** A list node stores a `BracketKind` (`Paren`, `Square`, `Brace`).
The printer emits the matching delimiters. The default dialect accepts only `(...)`.
It lexes `[`, `]`, `{`, `}` as ordinary symbol text. That matches v0.4.1 behavior.
Set `DialectConfig::enable_square_brackets` or `enable_brace_brackets` to parse
`[...]` or `{...}` as lists. The two kinds are independent. A mismatched closer
fails with `UnbalancedParen`. The error names the expected closer and the found
character. Consumers assign meaning to each kind. The core assigns none.

```rust
let mut dialect = s_expr_core::DialectConfig::default();
dialect.enable_square_brackets = true;
dialect.enable_brace_brackets = true;
let nodes = s_expr_core::parse_with_dialect("(a [b] {c})", &dialect).expect("parse ok");
assert_eq!(s_expr_core::pretty_print(&nodes), "(a [b] {c})");
assert_eq!(nodes[0].as_list().unwrap()[1].kind(), Some(s_expr_core::BracketKind::Square));
```

**Changelog:** v0.5.0 adds `BracketKind` and the two opt-in bracket flags above.
`Expr::List` changes from `List(Vec<Node>)` to `List(BracketKind, Vec<Node>)`.
Update direct constructors and matches. Use `Node::list` for paren lists and
`Node::list_with` for other kinds. v0.2.0 adds the `AtomKind::Float` atom (lexed from literals like `1.5`,
`-0.25`, `1e9`, `2.5E-3`; gated by `DialectConfig::enable_floats`, default on), plus
`node_at` and `LineIndex`.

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

Errors: `ParseError` has `code` (`ParseErrorCode`), `message`, `span`, and optional
`details`. Handle `UnbalancedParen`, `UnterminatedString`, `InvalidAtom`,
`LimitExceeded(_)`, `UnexpectedEof`.

## Development

- **Check:** `cargo fmt --all` then
  `cargo clippy --all-targets --all-features -- -D warnings` then `cargo test --all`
- **Coverage:** `cargo install cargo-llvm-cov` then
  `cargo llvm-cov --all-features --workspace` (CI: soft 75% threshold)
- **Fuzz:** `cargo fuzz run fuzz_parse_never_panics`, `cargo fuzz run fuzz_roundtrip`
  (targets in `fuzz/`)
- **Bench:** `cargo bench --bench parse_pretty`

Optional npm scripts (from repo root): `check:rust`, `cov:rust`, `bench:rust` — see
`package.json`.

## License

Apache-2.0
