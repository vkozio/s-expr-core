# 0001. Dialect atoms, slots, cursor, diagnostics, lossless formatting

Status: accepted
Scope: crate API (lexer, dialect, AST, errors, locate, pretty, format)
Date: 2026-12-26

## Context

Consumers that build an editor or analyzer on the raw `Node` tree need a
common layer that the crate did not provide. Each consumer re-implemented:

- Atom post-classification from `Symbol` text: unsigned suffixes, radix
  literals, special float/value words, and parameter prefixes.
- Hand-written `:keyword value` scans with different policies for unknown
  names, duplicates, missing values and odd tails.
- Thin node accessors (`symbol`, `keyword`, `string`, `integer`) that
  re-checked `AtomKind` although the AST already had `as_*` methods.
- Byte cursor location by text scanning, including identifier-character
  predicates and quote-state scans, because the crate exposed a node path
  but no atom-at-byte query.
- Diagnostics formatted with `Debug`, and parse failures collapsed into one
  code while the specific kind stayed inside message text.
- A lossless formatter with entry grouping, comment attachment, keyword
  classes and per-head option order, because the built-in printer rendered
  one line per list.

The crate now absorbs this generic layer. Consumers keep only their language
semantics: form meanings, type forms, value decoding and dialect preset
values.

## Decision

### 1. Dialect-owned atom classification

`DialectConfig` gains opt-in modes. Every mode is default-off, so the default
dialect and the grammar contract stay byte-identical:

- `uint_suffix: bool` — `<digits>u` becomes `AtomKind::Unsigned(u64)`.
  Overflow or a leading sign falls through to `Symbol`.
- `radix_integers: bool` — `-?(0x…|0b…)` becomes `AtomKind::Integer` on
  success. Overflow falls through to `Symbol`.
- `float_words: bool` — `nan`, `inf`, `-inf` become `AtomKind::Float`.
- `parameter_prefix: Option<char>` — `<prefix>name` becomes
  `AtomKind::Parameter(String)`. The stored text includes the prefix, so
  rendering is dialect-independent. Consumers strip the prefix with the same
  dialect config they used to parse.
- `value_words: &'static [&'static str]` — exact symbol text becomes
  `AtomKind::Word(String)`. This is a generic mechanism; the consumer
  supplies the word list.

Classification order is fixed: string, boolean, keyword, unsigned, radix,
float words, parameter, value word, integer, float, symbol. The lexer never
errors on unclassifiable atom text. The strict and recovering parsers use one
classification path. Pretty printing emits canonical spellings that
round-trip.

### 2. Slots

`Slots<'a>` is a non-owning view over a list's children:

- `Slots::of(node)` views all children; `Slots::suffix(node, from)` views a
  tail slice for backwards or partial scans.
- `positional(i)`, `named(name)`, `has(name)`, `flag(name)` query slots.
- `options(allowed, flags)` scans option pairs with one policy and returns
  `Vec<(&str, &Node)>` or a `ParseError`. The error kinds are unknown option,
  duplicate option, missing option value and odd arguments, each with the
  keyword node's span.

Per-form arity and allowed keyword tables remain consumer data.

### 3. Node accessors

Fallible `symbol()`, `keyword()`, `string()` and `integer()` accessors return
a spanned `ParseError` on mismatch. Consumers map the error to their own
diagnostic type.

### 4. Cursor API

One recovering parse can feed every editor feature. The crate guarantees:

- `atom_at(nodes, byte) -> Option<&Node>` returns the innermost atom or
  `Expr::Error` leaf containing the byte. The span test is end-inclusive.
- `node_at(nodes, byte) -> Vec<&Node>` returns the full ancestor path.
- `in_string_at(nodes, byte) -> bool` reports whether the byte is inside a
  string atom. It is a thin wrapper over `atom_at`.
- `LineIndex` is the byte to `(line, UTF-16 column)` conversion. Its `offset`
  clamps instead of wrapping.
- `ExprIter` and `AtomIter` support outline and symbol scans.

### 5. Diagnostics are data

`ParseErrorCode::name()` returns a stable snake_case string for every
variant, including the slot variants `unknown_option`, `duplicate_option`,
`missing_option_value` and `odd_arguments`. Codes are additive; renaming a
code is a breaking change.

Consumers publish parse errors from `Recovered.errors` directly: the code is
`name()`, and the range comes from the error span through `LineIndex`. Do not
format the enum with `Debug`, parse message text, or collapse distinct codes
into one bucket. Parse codes have error severity; a consumer may downgrade
severity.

### 6. Lossless formatter

The crate provides a formatter machine for grouping and layout, parameterized
by consumer tables:

- keyword classes per head: flags, variadic options, pair keywords and write
  body forms;
- option order lists per head;
- forced-break heads and tight blank-line groups;
- width and indent configuration.

Entry grouping, comment attachment and blank-line rules live in the crate.
Keyword class values, ordering lists and head names stay consumer data.
`pretty_print_with_comments` remains the simple canonical printer; the
lossless formatter is the formatting path.

The formatter preserves `Expr::Error` text by default. It returns `None` on an
error node only when `FormatConfig::strict_errors` is set.

Context-dependent layout that static tables cannot express is covered by the
additive extension API in [ADR 0002](./0002-context-layout-api.md).

### 7. Atom rendering

Consumers that keep their own output tree render atoms with the crate's
canonical spellings instead of per-kind format strings. No second atom
printer is needed.

## Non-goals

- No language semantics in the crate: no relation, rule, query, type-form or
  value-decoding knowledge. Units, tagged literals and domain values stay
  consumer-side.
- No second tree type. `Slots` is a view; consumer output trees stay
  consumer-side.
- The default dialect stays byte-identical. Every extension mode is
  default-off, and the grammar contract is unchanged.

## Consequences

Positive:

- Consumers delete re-implemented atom classification, option loops, node
  wrappers, text cursor scans, diagnostic formatting and formatter machinery.
- Strict parse, recovery, cursor location, diagnostics and formatting read one
  tree model from one crate version.
- Atom sign, overflow and fallback semantics are pinned by crate tests,
  including pretty round-trips for each kind.

Costs:

- Atom classification rules become a crate contract.
- Formatter tables and hook traits become a stability surface; grouping
  behavior changes are versioned.
- Two print paths remain intentionally: the canonical printer and the
  lossless formatter serve different jobs.

## Resolved questions

The following points were open during design. The shipped behavior and the
crate test suite settle them.

1. `Parameter` stores the full text including the configured prefix. The
   prefix is not stripped at parse time; consumers render and strip it with
   the same dialect config. Covered by the parameter atom tests.
2. The formatter preserves `Expr::Error` text by default (lossless). Refusal is
   opt-in through `FormatConfig::strict_errors`, which makes formatting return
   `None` when the recovered tree contains an error node. Covered by the
   formatter lossless and strict tests.
3. A keyword listed in `allowed` but not in `flags` is a value option. When it
   has no following node, `Slots::options` returns
   `ParseErrorCode::MissingOptionValue`. A bare keyword used as a positional
   value is not supported; consumers model keyword-shaped values as a nested
   list instead. Covered by the slots missing-value test.
