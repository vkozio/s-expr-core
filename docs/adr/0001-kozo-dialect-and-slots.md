# 0001. Kozo takes the whole generic layer: dialect atoms, slots, cursor, diagnostics, formatting

Status: accepted direction (owner request, 2026-12-26)
Scope: crate API (lexer, dialect, AST helpers, errors, locate, pretty, format)
Date: 2026-12-26

## Context

The primary consumer is kozo (`D:\prj\kozo`): `kozo-ir` short s-expr
front-end and `kozo-lang` editor support. Both are the owner's
projects, so the crate contract is free to move. Today kozo
re-implements, on top of the raw `Node` tree, a whole generic layer.
Inventory (file:line in kozo at time of writing):

**Atom post-classification** (kozo-ir `sexpr/short/expr.rs`, `term.rs`):
- `uint_literal`: `<digits>u` re-parsed from `Symbol` text.
- `radix_literal`: `-?(0x…|0b…)` re-parsed from `Symbol`, with its own
  sign/overflow rules; overflow falls to variable → `name.invalid`.
- `value_word`: `nan`/`inf`/`-inf`/`null` matched on symbol text.
- `$param`: prefix stripped/added by hand on both parse and print
  sides; three sites.
- legacy `String("…")` Debug spelling accepted in linked output
  (`term.rs` `is_legacy_string_form`) — kozo history, stays kozo-side
  until dropped, never enters the crate.
- `float_atom`/`vector_elem`: symbol-text float parsing duplicated
  because the lexer only yields `Float` for its own spellings.

**Option scanning** (kozo-ir `sexpr/short/`): five hand-written
`:keyword value` loops with divergent policies — module options
(`mod.rs`), import options (`mod.rs`, plus a positional version
string exception), relation options (`decl.rs`, 15 arms, per-arm
arity), query options (`query.rs`), rule modifiers (`rule.rs`, flags
only before the head), atom tail options (`head.rs`, scanned
backwards from the end), write-head pairs (`writehead.rs`). Duplicate
detection exists in some loops only; odd-tail and unknown-keyword
error texts are minted per form.

**Node accessors** (kozo-ir `sexpr/short/node.rs`): `list_children`,
`symbol`, `keyword`, `is_keyword`, `string`, `integer`, `shape`,
`err_at`, `map_span` — thin wrappers every consumer of a raw tree
needs. `symbol`/`keyword` even re-check `Expr::Atom(AtomKind::…)` by
hand although `Node` has `as_symbol`/`as_keyword`.

**Cursor location** (kozo-lang): `word_at` hand-scans text with a
hand-copied identifier-char predicate (`is_id_char`, comment admits it
mirrors the crate lexer), because the crate offers `node_at` (path)
but no atom-at-byte with kind. `string_literal_at` hand-scans quote
state — the tree already knows string atoms. `offset_at` re-counts
lines before delegating to `LineIndex`.

**Diagnostics** (kozo-lang `lib.rs`, kozo-ir `node.rs`):
`syntax_diagnostic` formats the code with `{:?}` (Debug of the enum);
`parse_diagnostic` collapses every parse failure to one code
(`sexpr.short.parse`) with the real kind buried in message text.
Slot/shape errors in kozo-ir are minted as free strings
(`sexpr.short.shape` is one bucket for everything).

**Formatting** (kozo-lang `format.rs` + `format_group.rs`, ~1600
lines): a full lossless formatter — recovering parse, comment
attachment, entry grouping (flag / kw-val / variadic / tag entries),
keyword-class tables, option ordering per form, width-driven layout —
built on the crate's `parse_recovering` and `pretty_print_with_comments`
but re-implementing grouping, attachment, and ordering because the
crate printer is single-line-per-list. The kozo-specific parts are
only the class tables and ordering lists (data); grouping/printing
machinery is generic s-expression formatting.

**Printing** (kozo-ir `sexpr/short/print.rs`, ~1000 lines): program →
`Out` tree → text, with its own atom rendering (`a(...)`, `:{}`
formatting, `$` re-addition). The tree-to-text half duplicates what a
generic printer over `Node` would do once values become nodes.

## Decision

The crate absorbs the generic layer. Kozo keeps only kozo semantics:
form meanings, type forms, value decoding, registry/manifest data,
and the dialect preset *values* (which modes, which words).

1. **Dialect-owned atom classification.** `DialectConfig` gains
   opt-in modes, default-off so the default dialect and CONTRACT
   grammar stay byte-identical:
   - `uint_suffix: bool` — `<digits>u` → `AtomKind::Unsigned(u64)`;
     overflow or sign → fall through to `Symbol`.
   - `radix_integers: bool` — `-?(0x…|0b…)` → `AtomKind::Integer` on
     success; overflow → `Symbol` fallthrough. Sign rules documented.
   - `float_words: bool` — `nan`/`inf`/`-inf` → `AtomKind::Float`.
   - `parameter_prefix: Option<char>` — `<prefix>name` →
     `AtomKind::Parameter(String)` storing the full text including the
     prefix, so printing is dialect-agnostic; accessor returns the
     name without the configured prefix is impossible without dialect
     state, so the stored text keeps the prefix and consumers strip
     with the same config they passed in. Documented.
   - `value_words: &'static [&'static str]` — exact symbol text →
     `AtomKind::Word(String)`. Generic mechanism; kozo configures
     `["null"]`.
   Classification order is fixed: string → boolean → keyword →
   unsigned → radix → float words → parameter → value word → integer
   → float → symbol. The lexer never errors on unclassifiable atom
   text. Pretty-print emits canonical spellings and round-trips.
   The recovering parser classifies identically (one lexer path).
2. **Slots primitive.** `Slots<'a>` is a view over a list's children
   (`Slots::of(node)`, `Slots::suffix(node, from)` for tail scans):
   - `positional(i)`, `named(name)`, `has(name)`, `flag(name)`;
   - `options(allowed, flags) -> Result<Vec<(&str,&Node)>, ParseError>`
     with one policy: unknown name, duplicate name, missing value,
     odd argument — four `ParseError`s with the keyword node's span.
   This replaces kozo's five option loops and the backwards tail scan
   (now `Slots::suffix` + `options`). Per-form arity tables are data
   passed by the consumer.
3. **Node accessors move in.** `symbol()`, `keyword()`, `string()`,
   `integer()` as fallible accessors returning `ParseError` with span
   on mismatch — the kozo `node.rs` helpers minus the diagnostic
   type. Consumers map `ParseError` 1:1 (decision 5).
4. **Cursor API for LSP.** One document parse (`parse_recovering`)
   feeds every editor feature. The crate guarantees and tests:
   - `atom_at(nodes, byte) -> Option<&Node>` — innermost atom or
     `Expr::Error` leaf containing the byte, end-inclusive; replaces
     `word_at` text scanning and gives kind+span in one call.
   - `node_at` (existing) — full path for container queries.
   - `LineIndex` — the only byte ↔ (line, UTF-16 col) conversion;
     `offset()` clamps instead of wrapping.
   - `in_string_at(nodes, byte)` — cursor inside a string atom,
     replacing quote-state scanning. (Thin wrapper over `atom_at`.)
   - Iterators over recovering trees (`ExprIter`/`AtomIter`, existing)
     for outline/symbol scans.
5. **Diagnostics are data.** `ParseErrorCode::name()` returns stable
   dotted strings for every variant, including new slot variants
   (`unknown_option`, `duplicate_option`, `missing_option_value`,
   `odd_arguments`). Codes are additive; renaming is a major event.
   The editor publishes `Recovered.errors` 1:1 into LSP diagnostics
   (code = `name()`, range from span via `LineIndex`) — no Debug
   formatting, no message parsing, no collapsing to one bucket.
   Severity is error for all parse codes; consumers may downgrade.
6. **Lossless formatting primitive.** The crate gains a formatter
   machine (grouping + layout) parameterized by data tables:
   - keyword classes per head: flags, variadic options, pair
     keywords;
   - option order lists per head;
   - width/indent options.
   Kozo's grouping algorithm (entries, comment attachment, blank-line
   rules) moves here as the generic implementation; kozo-lang keeps
   only its tables (`KeywordClasses`, `OrderingRules` values) and the
   language predicates that are genuinely kozo (write-verb body
   detection is a table, not code). `pretty_print_with_comments`
   remains the simple canonical printer; the formatter is the
   lossless one. Format returns `None` on any error node *only if*
   the consumer asks strict; default preserves `Expr::Error` text.
7. **Program printing stays kozo-side, atom rendering does not.**
   Kozo `print.rs` builds `Out` trees; rendering an `Out`/atom to text
   uses crate canonical atom spellings (decision 1) instead of
   hand-rolled `format!` per kind. No second printer.

## Non-goals

- No kozo semantics in the crate: no relation/rule/query knowledge, no
  type forms, no value decoding (`(bytes …)`, `(timestamp …)`, units
  stay consumer-side). The legacy `String("…")` spelling never enters.
- No second tree type. `Slots` is a view; `Out` stays kozo-side.
- Default dialect byte-identical: every mode default-off, CONTRACT
  grammar unchanged (§4.1 MAY clause used for extensions).

## Consequences

Positive:

- Kozo deletes: atom re-classification (`uint_literal`,
  `radix_literal`, `value_word`, `$` strip/add ×3, symbol-float
  parsing ×2), five option loops + tail scan, `node.rs` accessor
  wrappers, `word_at` + `is_id_char` + `string_literal_at` +
  `offset_at` line counting, `syntax_diagnostic` Debug formatting,
  and the formatter machinery (~1600 lines → tables).
- The editor's parse-once/read-many path is crash-consistent:
  strict parse, recovering parse, cursor location, diagnostics, and
  formatting all read one tree model from one crate version.
- Contract changes are free while kozo is the only consumer: shapes
  change here, once.

Costs:

- Atom rules become crate contract: sign/overflow/fallback semantics
  pinned by crate tests incl. pretty round-trip per kind.
- Formatter tables become the stability surface: grouping behavior
  changes are crate-versioned, kozo pins the version.
- Two print paths remain (canonical simple printer, lossless
  formatter) — documented, intentionally: different jobs.

## Touchpoints

Crate (`D:\prj\s-expr-core`):

- `src/dialect.rs`: new opt-in fields (decision 1).
- `src/lexer.rs` + `src/recover.rs` (`atom_kind`): classify per
  decision 1 through one shared path; `TokenKind` gains mirrors.
- `src/ast.rs`: `AtomKind::{Unsigned,Parameter,Word}` + `Node`
  accessors (`as_unsigned`, `as_parameter` (full text incl. prefix),
  `as_word`, plus decision-3 fallible accessors where they fit the
  existing `as_*` style).
- `src/pretty.rs`: canonical spellings for new kinds.
- New `src/slots.rs`: `Slots` (decision 2).
- `src/locate.rs`: `atom_at`, `in_string_at`.
- `src/error.rs`: slot variants + `name()` for all.
- New `src/format.rs`: lossless formatter machine (decision 6),
  parameterized by consumer tables.
- `src/lib.rs` exports; `README.md` API + changelog; `CONTRACT.md`
  additive dialect-extension note (§4.1), no renumbering.
- Version 0.6.0 (additive variants; downstream exhaustive matches
  break — accepted, recorded).

Kozo follow-up waves (separate changes, not this crate wave):
delete re-implementations listed in Context, adopt dialect preset,
consume `atom_at`/formatter, map `ParseErrorCode::name()` into
kozo's `DiagCode` registry (ADR 0073 there).

Open questions:

1. `Parameter` stores full text incl. prefix (decision 1) — confirm
   over stripped name + dialect at print site.
2. Formatter strictness default: preserve `Expr::Error` text
   (lossless) vs refuse — decision 6 says lossless default; confirm.
3. `Slots::options` error for a bare flag listed in `allowed` but not
   `flags`: treated as missing value — confirm no consumer needs
   bare-keyword-as-value.
