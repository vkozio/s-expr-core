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

### 2. Data first, one hook object

Grouping and name-based policy stay data. The existing tables already cover:

- keyword classes: flags, write/body forms, variadic options, pair-list
  keywords (`Classes`);
- per-head option order and import sorting (`OrderingRules`);
- heads that always break (`force_break_heads`);
- adjacent top-level blank-line groups (`tight_groups`).

Do not add parallel name-to-value slices for thresholds, header shapes or
prefix keywords. Those decisions depend on structure and context, so they go
through one optional trait object on `LangTables`:

```rust
pub trait LayoutHooks: Sync {
    fn header_range(&self, ctx: &LayoutCtx<'_>) -> Option<HeaderRange> { None }
    fn break_decision(&self, ctx: &LayoutCtx<'_>) -> BreakRule { BreakRule::Auto }
}
```

`LangTables` carries `hooks: Option<&'static dyn LayoutHooks>`. `None`
reproduces the generic data-driven behavior. A consumer supplies a static
hook implementation; no generics or lifetimes are added to the entry points.

`LayoutCtx` borrows the node tree and exposes the head symbol, node, children,
computed header extent, tables and config through read-only accessors.

Rules:

- Every method has a default. A consumer implements only the cases it needs.
- Hooks are pure: they inspect the context and return data. They do not print,
  do not mutate nodes and do not perform I/O.
- Returned values are decisions or indices, not formatted strings. The
  machine owns all text output.
- A hook never changes parse semantics. It affects layout only.

`header_range` returns `HeaderRange { token_count }` to override the default
header (the head plus one optional simple binding atom). The count is clamped
to the child range.

`break_decision` returns `Auto`, `ForceMultiLine`, or `ForceFlat`. `Auto` runs
the generic rules: breaking comments, forced-break heads, configured option
order, write forms with a body, the generic option-count threshold, pair-list
values and forced breaks in descendants. `ForceMultiLine` breaks immediately.
`ForceFlat` skips those rules, but a form that still exceeds the configured
width or carries a breaking comment breaks in the printer, so output stays
lossless and readable.

### 3. Losslessness and strictness

The existing contract is unchanged:

- Default mode preserves error-node text and comments.
- `FormatConfig::strict_errors` makes formatting return `None` on any error
  node.
- Hook decisions cannot drop, reorder semantics of, or rewrite source tokens.
  Reordering stays limited to declared option ordering, with comments
  attached to their moved entry.

### 4. Versioning

The API is additive. `LangTables` derives `Default` and `LangTables::empty()`
sets `hooks` to `None`. New trait methods get default implementations.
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

- Neutral fixture tests cover `break_decision` (`ForceMultiLine`, `ForceFlat`,
  `Auto`) and `header_range`, including that the machine invokes the hook.
- A table-only consumer and a hook consumer both format through
  `format_lossless_with`.
- Lossless mode preserves error text and comments; strict mode returns `None`
  on errors.
- Default output for consumers without hooks is unchanged; the existing
  formatter test suite stays green.
