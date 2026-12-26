# 0002. Context layout API for the lossless formatter

Status: accepted direction
Scope: crate formatter API (`format`, consumer tables, layout hooks)
Date: 2026-12-26

## Context

The formatter is table-driven. `LangTables` carries static data: keyword
classes, option order, forced-break heads, tight groups. This covers forms
whose layout depends only on the head name and on keyword class.

Some layout depends on structure and context that static tables cannot
express:

- Modifier tokens that print before a form header.
- Per-form thresholds for flat versus multi-line layout.
- Pair runs and body forms whose grouping differs from keyword/value options.
- Header length that is not one head token plus one optional compound token.

Consumers currently keep a private formatter to supply these rules. The
crate needs a general extension point so a consumer can describe layout
without forking the print machine.

## Decision

Add an additive, data-first context layout API. The generic machine keeps
ownership of traversal, comment attachment, width fitting and lossless
printing. Consumer code only answers narrow questions.

### 1. Layout context

For each list node the machine builds a `LayoutCtx`:

- head symbol and head node;
- child nodes and the computed header range;
- enclosing form kind, when the consumer supplies one;
- current indent, line width and source spans.

The context borrows the node tree. It exposes read-only accessors. It does
not expose mutable printer state.

### 2. Static rules first

Extend the existing tables before adding callbacks:

- `header_shapes`: head name to header token count, when the header is longer
  than the default one or two tokens.
- `break_thresholds`: head name to maximum flat child or entry count; the form
  breaks when the count is exceeded.
- `prefix_keywords`: head name to keywords that render as leading modifiers
  before the header, in source order.
- `pair_keywords` and `body_heads` already exist as class data; reuse them for
  grouping instead of adding parallel lists.

Static rules are `const` slices. They remain the stable, versioned surface.

### 3. Narrow context hook

When data is insufficient, add one optional trait object on `LangTables`:

```rust
pub trait LayoutHooks {
    fn header_range(&self, ctx: &LayoutCtx<'_>) -> Option<HeaderRange> { None }
    fn break_decision(&self, ctx: &LayoutCtx<'_>) -> BreakRule { BreakRule::Auto }
    fn entry_kind(&self, ctx: &LayoutCtx<'_>, index: usize) -> Option<EntryKind> { None }
    fn leading_modifiers(&self, ctx: &LayoutCtx<'_>) -> usize { 0 }
}
```

Rules:

- Every method has a default. A consumer implements only the cases it needs.
- Hooks are pure: they inspect the context and return data. They do not print,
  do not mutate nodes and do not perform I/O.
- Returned values are enums or indices, not formatted strings. The machine
  owns all text output.
- A hook never changes parse semantics. It affects layout only.
- `BreakRule` is `Auto`, `ForceMultiLine`, or `ForceFlat`. `ForceFlat` still
  yields to a hard width overflow or a breaking comment, so output stays
  lossless and readable.

### 4. Entry kinds

`EntryKind` names the grouping the machine already supports:

- `Flag`
- `KeywordValue`
- `Variadic`
- `PairRun`
- `TagPair`
- `Body`
- `Modifier`

The hook classifies a child when table data is not enough. The machine keeps
comment attachment and blank-line policy for every kind.

### 5. Losslessness and strictness

The existing contract is unchanged:

- Default mode preserves error-node text and comments.
- `FormatConfig::strict_errors` makes formatting return `None` on any error
  node.
- Hook decisions cannot drop, reorder semantics of, or rewrite source tokens.
  Reordering stays limited to declared option ordering, with comments
  attached to their moved entry.

### 6. Versioning

The API is additive. New table fields get defaults through `..Default::default()`
and `LangTables::empty()`. New trait methods get default implementations.
Consumers that do not set hooks keep byte-identical output.

## Non-goals

- No language vocabulary in the crate. Head names, keyword sets and form
  meanings stay consumer data.
- No second printer. Hooks return layout decisions; the machine prints.
- No mutable access to the tree or to printer buffers from a hook.
- No change to parsing, dialect classification or diagnostic codes.

## Consequences

Positive:

- Consumers can express context layout through tables plus one narrow hook
  instead of maintaining a forked formatter.
- The generic machine remains the single place for attachment, width and
  lossless rules.
- Existing table-only consumers are unaffected.

Costs:

- The hook trait becomes a stability surface. New methods must keep default
  implementations.
- Hook output is not independently printable; it is only valid as input to
  the machine.
- Consumer hook logic must stay pure and deterministic for a fixed tree and
  config.

## Acceptance

- Generic tests cover each static rule and each hook method with a small
  neutral fixture language.
- A table-only consumer and a hook consumer both format through
  `format_lossless_with`.
- Lossless mode preserves error text and comments; strict mode returns `None`
  on errors.
- Default output for consumers without hooks is unchanged.
