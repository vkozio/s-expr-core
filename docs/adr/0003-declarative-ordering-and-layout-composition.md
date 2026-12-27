# 0003. Declarative ordering and composable layout rules

Status: accepted direction
Scope: crate formatter API (`format`, ordering tables, value layouts)
Date: 2026-12-26
Supersedes: the `option_order` slice shape and the ordering parts of ADR 0002.
The additive hook and table direction of ADR 0002 stays in force; this ADR
replaces only the ordering data shape and adds layout kinds and modifier
decisions.

## Context

The formatter is assembled from static tables and narrow hooks. Two parts
still need a general, declarative shape.

First, option and entry ordering uses a single ordered name list per head.
That list gives the relative order of known names, but it does not state what
happens to names that the list does not mention. Today the machine applies
one fixed rule: unlisted entries keep their source order and follow the
listed entries. A consumer cannot choose to place unknown entries first,
keep them interleaved, or sort them alphabetically. The activation of
ordering is also implicit: a head is ordered only because an order slice
exists for it.

Second, some value lists need a render family that is not the generic
keyword/value entry layout: one child per line, children grouped as pairs, or
a header with leading modifiers. These families are currently described only
by consumer-specific printer forks. The crate needs vocabulary-free layout
kinds so a consumer selects a family by data instead of forking the printer.

The goal is that a consumer assembles formatting from reusable functions and
declarations: an ordering engine that sorts by a reference list with an
explicit policy for missing names, and layout rules that select break and
render behavior. No form or keyword meaning is hard-coded in the crate.

### Industry background

Ordering by a reference list is an established pattern with several names:

- Rank/index-map ordering, also called position-based ordering: each known
  name receives its position in the reference list as a sort key, and the
  entries are sorted by that key.
- Missing-placement policy: names absent from the reference list are a
  separate dimension. Common policies are tail placement, head placement, or
  preserving source order. A secondary key decides whether missing entries
  keep source order or sort alphabetically.
- Partial order and topological sorting express the more general case of
  before/after constraints. A single reference list plus a missing policy is
  sufficient for option and field ordering, so a constraint graph is not
  needed here.

The same principle appears in schema-declared field order, HTML attribute
ordering, import sorting, and formatter/linter option order: a declarative
reference order, an explicit rule for unlisted items, and a stable sort.

## Decision

Add a declarative ordering specification and a small set of layout kinds.
The machine keeps traversal, comment attachment, width fitting and printing.
Declarations and pure functions decide order and layout family.

### 1. Order specification

An `OrderSpec` is a reference order plus the policy for names it does not
list. It carries no head name; the head-to-specification mapping lives in the
table that uses it.

```rust
pub struct OrderSpec {
    /// Reference order. Position in this slice is the rank of a known name.
    pub known: &'static [&'static str],
    /// Where entries whose name is absent from `known` are placed.
    pub missing: MissingPlacement,
    /// Order of missing entries relative to each other.
    pub missing_order: MissingOrder,
}

pub enum MissingPlacement {
    /// Missing entries follow all known entries.
    Tail,
    /// Missing entries precede all known entries.
    Head,
    /// Known entries are ranked; missing entries keep their source positions
    /// relative to one another and are not moved across known entries.
    Preserve,
}

pub enum MissingOrder {
    /// Missing entries keep their original source order (stable).
    Source,
    /// Missing entries sort by name using byte-wise lexicographic order on
    /// the UTF-8 name (case-sensitive).
    Alphabetic,
}
```

There are three entry classes, not two:

1. **Known**: the entry has a name that appears in `known`.
2. **Unknown named**: the entry has a name absent from `known`.
3. **Unnamed**: the entry has no option name (a body atom, a tag/at entry, or
   a positional child). Unnamed entries are never reordered and never sorted
   alphabetically. They keep their source order and remain after all named
   entries, matching the pre-v0.8 printer rank of `order.len() + 1`.

Semantics:

- Known entries sort by their rank in `known`. `known` must contain unique
  names; if a duplicate is present, the first occurrence wins and later
  occurrences are ignored. Configuration is static, so this is not a runtime
  error.
- Unknown named entries are the "missing" set. `Tail` and `Head` move that
  block after or before the known block. Inside the block, `MissingOrder`
  selects source order or alphabetic order. The sort is stable, so source
  order is the default. Unnamed entries always stay last in source order.
- `Preserve` mixes ranked known entries with unknown named entries without
  moving unknown entries across known ones. It is a merge, not a sort:
  1. Split the input into known entries (with their rank) and other entries
     (unknown named and unnamed), remembering for each other entry how many
     known entries precede it in source order (its anchor).
  2. Emit known entries in rank order.
  3. Re-insert each other entry at its anchor, preserving source order among
     entries that share an anchor. Unknown named entries are not ranked;
     unnamed entries are never moved.
  This matches formatters that normalize the order of recognized options and
  leave everything else in its original neighborhood.
- `Preserve` already fixes unknown entries to source order, so
  `MissingOrder::Alphabetic` is incompatible with `Preserve`. A `Preserve`
  specification ignores `missing_order`; consumers should use `Source`. The
  combination is not an error, but alphabetic order is not applied.
- When `known` is empty, every named entry is unknown and `placement` has no
  effect: the engine only applies `missing_order`. This is how import sorting
  uses the same engine with `Alphabetic`.
- Comments are attached to their entry. When entries move, their attached
  leading, trailing and inline comments move with them. Ordering never
  detaches or duplicates a comment.

The reusable engine is a pure function over named entries. The higher-ranked
lifetime ties the returned name to the entry it was read from:

```rust
pub fn order_entries<T>(
    entries: &mut [T],
    name_of: impl for<'a> Fn(&'a T) -> Option<&'a str>,
    spec: &OrderSpec,
);
```

It ranks known names, applies the missing policy and the unnamed tail rule,
and performs a stable reorder. The printer and the import sorter both call
this function; there is no separate ordering implementation per form.

### 2. Activation is explicit and per head

`LangTables` maps a head to its ordering specification. The presence of a row
activates ordering for that head; heads without a row are not reordered.

```rust
pub struct OrderingRules {
    /// `(head, specification)` rows. First match wins. `"*"` matches any head.
    pub orders: &'static [(&'static str, OrderSpec)],
    /// Sort contiguous top-level import runs. Import ordering uses the same
    /// engine with alphabetic order and no known list.
    pub sort_imports: bool,
}
```

The previous `option_order: &[(&str, &[&str])]` shape is expressed as an
`OrderSpec` with `missing = Tail`, `missing_order = Source`. To avoid a silent
source break, `OrderingRules` keeps the old `option_order` field as a
deprecated conversion input for one minor version: when `orders` is empty, the
machine builds `OrderSpec` rows from `option_order`. The old field is marked
`#[deprecated]` and removed in the next minor version. New consumers use
`orders`. `ValueContextRule` gains the `layout` field with a default of
`ValueLayout::Entries`; because struct literals cannot use field defaults, the
crate provides `ValueContextRule::new(parent, keyword, break_rule)` plus a
`with_layout` builder, and the consumer preset migrates its literals in the
same change.

### 3. Value layout kind

A value-context rule selects both a break policy and a render family. The
render family is vocabulary-free: it describes structure, not a consumer
form.

```rust
pub enum ValueLayout {
    /// Generic keyword/value entry printing.
    Entries,
    /// Every child after the header is its own indented line.
    Items,
    /// Children are grouped as two-node pairs; one pair group per line.
    Pairs,
}

pub struct ValueContextRule {
    pub parent_head: &'static str, // "*" wildcards any head
    pub keyword: &'static str,     // "*" wildcards any keyword
    pub layout: ValueLayout,
    pub break_rule: ValueBreak,
}
```

The machine provides generic renderers for each kind:

- `Entries`: the existing entry, comment and width behavior.
- `Items`: one child per indented line, with normal comment attachment.
- `Pairs`: children are read as consecutive groups. A leading tag/at marker
  may start a group; otherwise a group is two nodes. Each group prints on one
  line when it fits, and breaks with the shared width and indent rules
  otherwise. Comments attach to the group they belong to.

`ValueBreak` decides whether the value list is forced to break; `ValueLayout`
decides how it prints once broken. A context may force a break with `Entries`
layout, or select `Items`/`Pairs` and let width decide.

### 4. Header modifiers

Leading modifiers that must break before a form header are a structured
decision, not a printer callback. The hook returns data the machine already
knows how to print:

```rust
pub enum ModifierLayout {
    /// Generic header plus entries.
    Default,
    /// Modifiers stay on the header line while the header fits the configured
    /// width; when it does not, the first `modifier_count` modifiers break
    /// onto their own lines before the body.
    Auto { modifier_count: usize },
    /// The first `modifier_count` modifiers always print on their own lines
    /// after the head line, regardless of width.
    BreakBeforeHeader { modifier_count: usize },
}
```

`LayoutHooks::modifier_layout(&LayoutCtx) -> ModifierLayout` defaults to
`Default`. The machine owns text output and comment attachment; the hook only
returns the decision and split index. This keeps the escape hatch free of
printer buffers and rendered strings.

Interaction with `header_range` (ADR 0002): `modifier_layout` is applied first
and only decides whether modifier tokens break away from the head line.
`header_range` then decides how many tokens of the remaining head-plus-binding
header stay grouped. They are not mutually exclusive: modifiers are removed
from the header extent before `header_range` is consulted. When
`modifier_layout` returns `Default`, `header_range` behaves exactly as in
ADR 0002. The machine clamps both counts to the child range and never drops a
token.

### 5. Composition

A consumer formatter is assembled from:

1. keyword classes (`Classes`);
2. ordering rows and import sorting (`OrderingRules` + `OrderSpec`);
3. break and layout context rows (`value_contexts`, thresholds, forced heads);
4. header arity and tight groups;
5. an optional hook for decisions that are real consumer code: write-body
   clause classification and modifier-header splits.

The crate contains no consumer head or keyword names. Empty tables and the
default hook reproduce generic s-expression formatting.

### 6. Versioning and compatibility

- Output compatibility: consumers that set neither `orders`, layout kinds nor
  modifier decisions keep the v0.7 default output. The default `OrderSpec`
  translation is tail/source, which matches the previous rank behavior,
  including the unnamed tail class.
- Source compatibility: the `option_order` field stays readable through a
  deprecated bridge for one minor release. The new `orders`, `layout`,
  `OrderSpec` and modifier hook are additive. The bridge and the interim
  v0.7-only `is_write_body_atom` name are removed in the following minor
  release.
- Version: this ships as v0.8.0 (new public types and a defaulted hook
  method). README changelog and the workspace version are updated in the
  release commit.
- The hook trait keeps every new method defaulted, so existing `LayoutHooks`
  implementations continue to compile.

## Non-goals

- No topological or before/after constraint solver. Reference lists plus
  missing placement cover option, field and import ordering.
- No consumer vocabulary in the crate. All names arrive through tables.
- No second or forkable printer. Layout kinds and modifier decisions are
  data; the machine prints.
- No mutable tree or printer access from hooks. Hooks remain pure decisions.
- No change to parsing, dialect classification, slots or diagnostic codes.
- Byte-identical output to a specific consumer fork is not a goal. The generic
  renderers are valid and idempotent; exact historical spacing is a consumer
  preset concern and may be refined separately.

## Consequences

Positive:

- Ordering is declarative and reusable: one engine handles options, fields and
  imports, with explicit tail/head/preserve and source/alphabetic policy.
- Activation is data: adding ordering or a layout family for a form is a table
  row, not a printer branch.
- Pair, item and modifier layouts have generic renderers, so consumers do not
  fork the print machine.
- Comments and idempotency remain machine invariants across all layouts.

Costs:

- `OrderSpec` and the layout kinds become a stability surface. New variants
  need additive handling and defaults.
- `MissingPlacement::Preserve` is more complex than tail/head because it mixes
  ranked known entries with source-positioned missing entries; its stable
  behavior must be pinned by tests.
- Generic `Pairs` grouping assumes regular two-node or tag-led groups;
  irregular consumer structures stay on `Entries` or a narrow hook.

## Acceptance

- Neutral fixture tests use fake head and keyword names only.
- Ordering tests cover: known rank order; unknown named tail and head; the
  unnamed class staying last in source order and never sorting; source vs
  alphabetic missing order; `Preserve` anchor-merge interleaving; duplicate
  names in `known` (first wins); stable order of equal keys; comments moving
  with reordered entries; first matching order row and `"*"` wildcards; and
  the deprecated `option_order` bridge producing the same order as an
  equivalent `OrderSpec`.
- Layout tests cover `Items` one-per-line, `Pairs` grouping (including an odd
  trailing node and tag-led groups) and pair comments, break policies,
  `ModifierLayout::Auto` fitting vs breaking, `BreakBeforeHeader`, and the
  precedence with `header_range`.
- Idempotency: formatting an already formatted source does not change it for
  every layout and ordering mode.
- Lossless mode preserves error text and comments; strict mode returns `None`
  on recovered errors.
- `cargo test --all-features`, clippy with `-D warnings`, and `cargo fmt
  --check` are green.
- Consumer preset migration (kozo tables onto `OrderSpec`, value layouts and
  modifier policy) is tracked in the consumer repository and is not an
  acceptance criterion of this neutral crate ADR.
