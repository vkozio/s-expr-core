//! Lossless, table-driven s-expression formatter.
//!
//! Generic formatting machine ported from the `kozo-lang` formatter
//! (`kozo-ide` `ks-lsp-proto::formatter`, migrated 2026-12-20). The crate
//! carries no language vocabulary: keyword classes, per-head option order,
//! forced-break heads and tight blank-line groups are all supplied as
//! consumer data in [`LangTables`].
//!
//! # Layout model
//!
//! Each list is grouped into [`Entry`] values (single atoms, bare flags,
//! `keyword value` pairs, variadic options and `@tag expr` pairs). Entries are
//! ordered by the consumer table, and comments are re-attached to the ordered
//! entries by source span, so reordering options never detaches their
//! comments. A list renders flat when it fits [`FormatConfig::max_width`] and
//! has no breaking comment; otherwise it breaks onto indented lines. Heads
//! listed in [`LangTables::force_break_heads`] always break (this is how a
//! consumer expresses "relation/query/… bodies are multi-line" without the
//! generic crate knowing those names).
//!
//! # Losslessness
//!
//! The default config preserves comment and error source text. Parse errors
//! do not refuse formatting unless [`FormatConfig::strict_errors`] is set; in
//! lossless mode [`Expr::Error`] raw text is printed verbatim. Text policies
//! that can touch multi-line raw spans (CRLF conversion, trailing-whitespace
//! trimming) are explicit and documented on the config fields.

use crate::ast::{AtomKind, Expr, Node};
use crate::dialect::DialectConfig;
use crate::line_index::LineIndex;
use crate::recover::parse_recovering;
use crate::span::Span;
use crate::trivia::{Comment, CommentKind};

mod group;

// ---------------------------------------------------------------------------
// Configuration and consumer tables
// ---------------------------------------------------------------------------

/// Output line ending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    /// Unix `\n`. The canonical printer emits this; selecting it performs no
    /// replacement.
    #[default]
    Lf,
    /// Windows `\r\n`. Explicit opt-in: normalization also applies to line
    /// breaks inside multi-line string atoms, block comments and preserved
    /// error text.
    CrLf,
}

/// Layout and losslessness knobs for [`format_lossless_with`].
///
/// Every field is honored by the printer. There are no accepted-but-ignored
/// options.
#[derive(Debug, Clone)]
pub struct FormatConfig {
    /// Maximum line width before a list is broken onto multiple lines.
    /// `0` disables width-driven breaking (comment/forced breaks still apply).
    pub max_width: usize,
    /// Spaces per indentation level.
    pub indent_width: usize,
    /// Output line ending. Default [`LineEnding::Lf`].
    pub line_ending: LineEnding,
    /// Ensure the formatted source ends with a newline. Default `true`.
    pub final_newline: bool,
    /// Trim trailing spaces/tabs on rendered comment and output lines.
    /// Default `true`. This is a text policy and may normalize trailing
    /// whitespace inside preserved raw spans; set `false` for strict
    /// byte-preservation of those regions.
    pub trim_trailing_whitespace: bool,
    /// Collapse runs of two or more blank lines between top-level forms to a
    /// single blank line. Default `true`.
    pub collapse_blank_lines: bool,
    /// Remove leading blank lines at file start and trailing blank lines at
    /// file end. Default `true`.
    pub trim_file_blank_lines: bool,
    /// Collapse blank lines between adjacent top-level nodes that belong to
    /// the same consumer-defined group (see [`LangTables::tight_groups`]).
    /// Default `true`. Detached comments and explicit multi-blank boundaries
    /// are preserved even when this is set.
    pub tight_adjacent_groups: bool,
    /// When `true`, any parse error in the recovered tree makes
    /// [`format_lossless`] return `None`. When `false` (the default), error
    /// node source text is preserved and formatting still returns output.
    pub strict_errors: bool,
}

impl Default for FormatConfig {
    fn default() -> Self {
        Self {
            max_width: 100,
            indent_width: 2,
            line_ending: LineEnding::Lf,
            final_newline: true,
            trim_trailing_whitespace: true,
            collapse_blank_lines: true,
            trim_file_blank_lines: true,
            tight_adjacent_groups: true,
            strict_errors: false,
        }
    }
}

impl FormatConfig {
    fn newline(&self) -> &'static str {
        match self.line_ending {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }
}

/// Keyword classification tables supplied by the consumer.
///
/// All fields are static name lists; the generic crate carries no knowledge of
/// what a form or keyword means. Empty tables reproduce generic s-expression
/// formatting.
#[derive(Debug, Clone, Default)]
pub struct Classes {
    /// Bare flag keywords (no following value node), e.g. `:stored`.
    pub flags: &'static [&'static str],
    /// Form heads whose body may contain write/body atoms rather than a flat
    /// option suffix (e.g. insert/update forms). Drives variadic/body grouping.
    pub write_forms: &'static [&'static str],
    /// Keywords whose value is a variadic sequence of body/value nodes.
    pub variadic_options: &'static [&'static str],
    /// Keywords whose value is a pair list. Recorded for consumer grouping;
    /// the generic printer treats the value as a nested list.
    pub pair_list_keywords: &'static [&'static str],
}

impl Classes {
    /// Whether `kw` is a bare flag.
    pub fn is_flag(&self, kw: &str) -> bool {
        self.flags.contains(&kw)
    }
    /// Whether `head` is a write form.
    pub fn is_write_form(&self, head: &str) -> bool {
        self.write_forms.contains(&head)
    }
    /// Whether `kw` takes a variadic value.
    pub fn is_variadic_option(&self, kw: &str) -> bool {
        self.variadic_options.contains(&kw)
    }
    /// Whether `kw` takes a pair-list value.
    pub fn is_pair_list_keyword(&self, kw: &str) -> bool {
        self.pair_list_keywords.contains(&kw)
    }
}

/// Where entries whose name is absent from an [`OrderSpec`] reference list
/// are placed relative to the known entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MissingPlacement {
    /// Missing named entries follow all known entries.
    #[default]
    Tail,
    /// Missing named entries precede all known entries.
    Head,
    /// Known entries are ranked; missing named entries keep their source
    /// neighborhood and are merged back at their source anchor.
    Preserve,
}

/// Order of missing named entries relative to one another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MissingOrder {
    /// Keep original source order (stable).
    #[default]
    Source,
    /// Sort by name, byte-wise lexicographic and case-sensitive.
    Alphabetic,
}

/// Declarative ordering policy for the named entries of one form.
///
/// `known` is the reference order: each known name receives its position as
/// a rank. Names absent from `known` are the missing set; `placement` and
/// `missing_order` decide where that block goes and how it is ordered. Entries
/// with no name (body atoms, tag entries) are unnamed and always stay last in
/// source order; they are never sorted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OrderSpec {
    /// Reference order of known names. First occurrence wins if duplicated.
    pub known: &'static [&'static str],
    /// Placement of unknown named entries relative to known entries.
    pub placement: MissingPlacement,
    /// Order of unknown named entries inside their block. Ignored when
    /// `placement` is [`MissingPlacement::Preserve`].
    pub missing_order: MissingOrder,
}

/// Per-head option ordering and top-level import sorting rules.
#[derive(Debug, Clone, Default)]
pub struct OrderingRules {
    /// `(head, specification)` rows. First exact match wins; `"*"` matches any
    /// head. A row activates ordering for that head; heads without a row are
    /// not reordered.
    pub orders: &'static [(&'static str, OrderSpec)],
    /// Deprecated interim shape: `(head, ordered names)`. Used only as a
    /// fallback when `orders` has no row for a head, translated to a tail/
    /// source [`OrderSpec`]. Removed in the next minor release.
    #[deprecated(note = "use OrderingRules.orders with OrderSpec; bridge removed next minor")]
    pub option_order: &'static [(&'static str, &'static [&'static str])],
    /// Sort contiguous top-level `import` runs by imported name. Default
    /// `false`; consumers with an import form opt in.
    pub sort_imports: bool,
}

impl OrderingRules {
    /// The configured [`OrderSpec`] for `head`, if any. An exact `orders` row
    /// is preferred over a `"*"` wildcard row; among equal specificity the
    /// first table row wins. If no `orders` row matches, the deprecated
    /// `option_order` bridge is translated to a tail/source spec.
    pub fn order_for(&self, head: &str) -> Option<OrderSpec> {
        let mut best: Option<(u8, OrderSpec)> = None;
        for (pattern, spec) in self.orders {
            let exact = *pattern == head;
            let wildcard = *pattern == "*";
            if !exact && !wildcard {
                continue;
            }
            let specificity = u8::from(exact);
            if best.is_none_or(|(s, _)| specificity > s) {
                best = Some((specificity, *spec));
            }
        }
        if let Some((_, spec)) = best {
            return Some(spec);
        }
        #[allow(deprecated)]
        let legacy = self
            .option_order
            .iter()
            .find(|(h, _)| *h == head)
            .map(|(_, order)| OrderSpec {
                known: order,
                placement: MissingPlacement::Tail,
                missing_order: MissingOrder::Source,
            });
        legacy
    }
}

/// Reorder a slice of named entries according to `spec`.
///
/// `name_of` returns the option/entry name, or `None` for an unnamed entry.
/// The sort is stable. See [`OrderSpec`] for the three entry classes and the
/// preserve-merge semantics.
pub fn order_entries<'n, T: Clone>(
    entries: &mut [T],
    name_of: impl for<'a> Fn(&'a T) -> Option<&'n str>,
    spec: &OrderSpec,
) {
    if spec.known.is_empty() {
        // No reference list: every named entry is missing. Placement is
        // meaningless; only the missing order applies. Unnamed stay in place.
        if spec.missing_order == MissingOrder::Alphabetic {
            entries.sort_by(|a, b| match (name_of(a), name_of(b)) {
                (Some(x), Some(y)) => x.cmp(y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            });
        }
        return;
    }

    let rank = |name: &str| -> Option<usize> { spec.known.iter().position(|k| *k == name) };

    // Classify each entry. Known carry their rank; unknown named and unnamed
    // are kept as the "other" sequence with a source anchor (number of known
    // entries preceding them in the original order).
    struct Other {
        index: usize,
        anchor: usize,
        named: bool,
    }

    let mut known_seen = 0usize;
    let mut others: Vec<Other> = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        let is_known = match name_of(entry) {
            Some(name) => rank(name).is_some(),
            None => false,
        };
        if is_known {
            known_seen += 1;
        } else {
            let named = name_of(entry).is_some();
            others.push(Other {
                index: i,
                anchor: known_seen,
                named,
            });
        }
    }

    // Build the desired order of original indices.
    let known_count = known_seen;
    let mut result_idx: Vec<usize> = Vec::with_capacity(entries.len());

    // Known indices sorted by rank, stable on ties (duplicate ranks do not
    // occur because known names are unique; first occurrence wins).
    let mut known_idx: Vec<usize> = (0..entries.len())
        .filter(|&i| name_of(&entries[i]).and_then(rank).is_some())
        .collect();
    known_idx.sort_by(|&a, &b| {
        let ra = name_of(&entries[a]).and_then(rank).unwrap_or(0);
        let rb = name_of(&entries[b]).and_then(rank).unwrap_or(0);
        ra.cmp(&rb)
    });

    // Unknown named and unnamed, in source order, optionally alphabetic for
    // the named missing block.
    let mut missing_named: Vec<usize> =
        others.iter().filter(|o| o.named).map(|o| o.index).collect();
    if spec.placement != MissingPlacement::Preserve
        && spec.missing_order == MissingOrder::Alphabetic
    {
        missing_named.sort_by(|&a, &b| {
            let na = name_of(&entries[a]).unwrap_or("");
            let nb = name_of(&entries[b]).unwrap_or("");
            na.cmp(nb)
        });
    }
    let unnamed: Vec<usize> = others
        .iter()
        .filter(|o| !o.named)
        .map(|o| o.index)
        .collect();

    match spec.placement {
        MissingPlacement::Tail => {
            result_idx.extend(known_idx);
            result_idx.extend(missing_named);
            result_idx.extend(unnamed);
        }
        MissingPlacement::Head => {
            result_idx.extend(missing_named);
            result_idx.extend(known_idx);
            result_idx.extend(unnamed);
        }
        MissingPlacement::Preserve => {
            // Anchor merge: walk source order; emit known in rank order, and
            // re-insert each other entry at the anchor (known-before count).
            // We reconstruct by iterating anchors 0..=known_count and, at each
            // anchor, emitting the next ranked known then the others anchored
            // there.
            let mut other_by_anchor: Vec<Vec<usize>> =
                (0..=known_count).map(|_| Vec::new()).collect();
            for o in &others {
                other_by_anchor[o.anchor].push(o.index);
            }
            let mut known_iter = known_idx.into_iter();
            for (anchor, anchored) in other_by_anchor.iter_mut().enumerate() {
                if anchor > 0 {
                    if let Some(k) = known_iter.next() {
                        result_idx.push(k);
                    }
                }
                // `others` is in source order, so indices within an anchor are
                // already ascending; sort_by_key makes the invariant explicit.
                anchored.sort_by_key(|&i| i);
                result_idx.extend(anchored.iter().copied());
            }
        }
    }

    // Apply the permutation. `result_idx` is a permutation of `0..len`, so the
    // source vector has every element exactly once. Clone is required because
    // a borrowed slice cannot be moved out element-wise without unsafe.
    debug_assert_eq!(result_idx.len(), entries.len());
    debug_assert!(is_permutation(&result_idx, entries.len()));
    let original: Vec<T> = entries.to_vec();
    for (dest, &src) in result_idx.iter().enumerate() {
        entries[dest] = original[src].clone();
    }
}

/// Whether `perm` contains every index `0..n` exactly once.
fn is_permutation(perm: &[usize], n: usize) -> bool {
    if perm.len() != n {
        return false;
    }
    let mut seen = vec![false; n];
    for &i in perm {
        if i >= n || seen[i] {
            return false;
        }
        seen[i] = true;
    }
    true
}

// ---------------------------------------------------------------------------
// Context layout hooks
// ---------------------------------------------------------------------------

/// The generic keyword-option count at or above which a form breaks onto
/// multiple lines when no consumer threshold or hook overrides it.
pub const DEFAULT_BREAK_THRESHOLD: usize = 5;

/// Read-only context for one list node passed to [`LayoutHooks`].
///
/// The context borrows the node tree and the active tables. Hooks inspect it
/// and return layout decisions; they never print, mutate nodes or perform
/// I/O.
pub struct LayoutCtx<'a> {
    /// Head symbol of the list, or `""` when the first child is not a symbol.
    pub head: &'a str,
    /// The list node being laid out.
    pub node: &'a Node,
    /// Direct children of the list, including the head.
    pub children: &'a [Node],
    /// Computed header token range: `children[..header_end]` are the header.
    pub header_end: usize,
    /// Active consumer tables.
    pub lang: &'a LangTables,
    /// Active formatter config.
    pub config: &'a FormatConfig,
}

impl<'a> LayoutCtx<'a> {
    /// The head symbol of the list.
    pub fn head(&self) -> &str {
        self.head
    }

    /// Direct children of the list.
    pub fn children(&self) -> &'a [Node] {
        self.children
    }

    /// The list node being laid out.
    pub fn node(&self) -> &'a Node {
        self.node
    }

    /// Number of leading children treated as the header.
    pub fn header_end(&self) -> usize {
        self.header_end
    }

    /// Active consumer tables.
    pub fn lang(&self) -> &'a LangTables {
        self.lang
    }

    /// Active formatter config.
    pub fn config(&self) -> &'a FormatConfig {
        self.config
    }
}

/// Header range override. The default header is the head plus an optional
/// simple second atom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderRange {
    /// Number of header tokens, including the head symbol.
    pub token_count: usize,
}

/// Multi-line decision for one list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BreakRule {
    /// Use the generic data-driven decision.
    #[default]
    Auto,
    /// Force the form onto multiple lines.
    ForceMultiLine,
    /// Keep the form flat when it fits. A hard width overflow or a breaking
    /// comment still forces a break, so output stays lossless and readable.
    ForceFlat,
}

/// Break policy for the value list of a `parent_head keyword` option.
///
/// The generic printer evaluates this against the value list's direct child
/// count. It carries no language vocabulary; the consumer supplies the
/// `(parent_head, keyword)` rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ValueBreak {
    /// Use the generic descendant/width decision.
    #[default]
    Auto,
    /// Break whenever the value list has at least one child.
    AlwaysNonEmpty,
    /// Break when the child count is at least `n`.
    ChildrenAtLeast(usize),
    /// Break when the child count is greater than `n`.
    ChildrenMoreThan(usize),
    /// Do not force a break from child count. The value list is laid out
    /// vertically only when the flat rendering exceeds the configured width,
    /// when it contains a line comment, or when the source already places a
    /// physical line break between its children (preserve the author's
    /// multi-line mode). This is the standard "fit, else preserve/break"
    /// behavior of code formatters.
    FitOrPreserveLines,
    /// Never force a context break; width and descendant rules still apply.
    Never,
}

/// Render family for a value list once the printer lays it out across lines.
///
/// This is vocabulary-free: it describes structure, not a consumer form. The
/// generic machine owns the actual printing for each family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ValueLayout {
    /// Generic keyword/value entry printing.
    #[default]
    Entries,
    /// Every child after the header is its own indented line.
    Items,
    /// Children are read as consecutive two-node groups; a leading tag/at
    /// marker may start a group. One group prints per line when broken.
    Pairs,
}

/// One data-driven break and layout rule for the value list of a
/// `(parent head, keyword)` option.
///
/// `parent_head` or `keyword` may be `"*"` to wildcard that side. `break_rule`
/// decides whether the value list is forced to break; `layout` selects the
/// generic render family used once it breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValueContextRule {
    /// Head symbol of the enclosing form, or `"*"` for any head.
    pub parent_head: &'static str,
    /// Option keyword name without the leading colon, or `"*"` for any kw.
    pub keyword: &'static str,
    /// Break policy for the value list.
    pub break_rule: ValueBreak,
    /// Render family for the broken value list.
    pub layout: ValueLayout,
}

impl ValueContextRule {
    /// Create a context rule with the generic [`ValueLayout::Entries`] layout.
    pub const fn new(
        parent_head: &'static str,
        keyword: &'static str,
        break_rule: ValueBreak,
    ) -> Self {
        Self {
            parent_head,
            keyword,
            break_rule,
            layout: ValueLayout::Entries,
        }
    }

    /// Set the render family. Const builder for static table literals.
    pub const fn with_layout(mut self, layout: ValueLayout) -> Self {
        self.layout = layout;
        self
    }
}

/// Modifier-header layout decision for one list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModifierLayout {
    /// Generic header plus entries.
    #[default]
    Default,
    /// Modifiers stay on the header line while it fits; when it does not, the
    /// first `modifier_count` modifiers break onto their own lines.
    Auto {
        /// Number of leading modifier children the form may carry.
        modifier_count: usize,
    },
    /// The first `modifier_count` modifiers always print on their own lines
    /// after the head line, regardless of width.
    BreakBeforeHeader {
        /// Number of leading modifier children the form may carry.
        modifier_count: usize,
    },
}

/// Optional pure layout policy.
///
/// Every method has a default that reproduces the generic data-driven
/// behavior. Consumers implement only the cases they need. Returned values
/// are decisions or indices, never formatted strings; the printer owns all
/// text output. Hooks affect layout only and never change parse semantics.
///
/// Most policy is data: keyword classes, ordering, forced-break heads, value
/// contexts, header arity and thresholds live on [`LangTables`]. Hooks cover
/// the few decisions that are real consumer code: write-body atom vocabulary,
/// header/break overrides, and structured modifier-header layout.
pub trait LayoutHooks: Sync {
    /// Override the header token count for a list. Return `None` to use the
    /// table value or the generic default (head plus one optional simple
    /// binding atom).
    fn header_range(&self, _ctx: &LayoutCtx<'_>) -> Option<HeaderRange> {
        None
    }

    /// Override the flat-versus-multi-line decision for a list. Return
    /// [`BreakRule::Auto`] to use the generic rules.
    ///
    /// [`BreakRule::ForceFlat`] is not absolute: a form that does not fit the
    /// configured width or carries a breaking comment still breaks, so output
    /// stays lossless and readable.
    fn break_decision(&self, _ctx: &LayoutCtx<'_>) -> BreakRule {
        BreakRule::Auto
    }

    /// Decide whether a child clause of a write form is a body clause.
    ///
    /// `write_head` is the write-form head; `clause_head` is the head symbol
    /// of a child list (for a bare atom child this is its text). The default
    /// returns [`ClauseBody::Generic`], which uses the printer's structural
    /// detection. Return [`ClauseBody::Body`] for consumer body heads and
    /// [`ClauseBody::NotBody`] for heads that must never count as a body
    /// (this suppresses the generic structural guess for that clause).
    fn write_body_clause(&self, _write_head: &str, _clause_head: &str) -> ClauseBody {
        ClauseBody::Generic
    }

    /// Decide modifier-header layout for a list. The default is
    /// [`ModifierLayout::Default`] (generic header and entries). Return
    /// [`ModifierLayout::Auto`] or [`ModifierLayout::BreakBeforeHeader`] with
    /// the leading modifier count to break modifiers onto their own lines.
    ///
    /// Applied before [`Self::header_range`]: modifier tokens are removed from
    /// the header extent before the remaining header range is resolved.
    fn modifier_layout(&self, _ctx: &LayoutCtx<'_>) -> ModifierLayout {
        ModifierLayout::Default
    }
}

/// Consumer decision for one write-form child clause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClauseBody {
    /// Use the generic structural body detection.
    #[default]
    Generic,
    /// The clause is a body clause; force the write form to break.
    Body,
    /// The clause is not a body clause; do not apply the generic guess to it.
    NotBody,
}

/// Consumer-supplied language tables: keyword classes, ordering, and
/// data-driven layout hints.
#[derive(Clone, Default)]
pub struct LangTables {
    /// Keyword class tables.
    pub classes: Classes,
    /// Option ordering and import sorting.
    pub ordering: OrderingRules,
    /// List heads whose bodies always break onto multiple lines (even when
    /// they would fit on one). Empty by default.
    pub force_break_heads: &'static [&'static str],
    /// Heads whose non-keyword children after the form name are body clauses.
    ///
    /// For these heads, more than one positional body clause forces vertical
    /// layout: each clause prints on its own line (the Lisp/Datalog tradition
    /// for rule/query bodies). A single short clause may still hang on the
    /// header line. Keyword/value options are header options and are not
    /// counted as clauses. Empty by default; the crate carries no vocabulary.
    pub body_clause_heads: &'static [&'static str],
    /// Groups of top-level head names whose adjacent nodes collapse blank
    /// lines between them when
    /// [`FormatConfig::tight_adjacent_groups`] is set. Empty by default.
    pub tight_groups: &'static [&'static [&'static str]],
    /// Value-list layout and break rules keyed by `(parent_head, keyword)`.
    /// First match wins; `"*"` wildcards either side. Empty by default.
    pub value_contexts: &'static [ValueContextRule],
    /// Number of leading binding atoms kept on the header line per head:
    /// `(head, count)` where count excludes the head symbol. Heads not listed
    /// use the generic heuristic (one extra simple atom).
    pub header_binding_atoms: &'static [(&'static str, usize)],
    /// Force a break when a form of `head` has more than `n` direct children:
    /// `(head, n)`. Empty by default.
    pub break_if_children_above: &'static [(&'static str, usize)],
    /// Force a break when a form of `head` has at least `n` keyword options:
    /// `(head, n)`. Heads not listed use the generic option-count threshold.
    pub break_if_keyword_options_at_least: &'static [(&'static str, usize)],
    /// Optional context hook for decisions that static tables cannot express.
    /// `None` reproduces the generic data-driven behavior.
    pub hooks: Option<&'static dyn LayoutHooks>,
}

impl LangTables {
    /// Empty tables: generic formatting with no consumer-specific names.
    pub const fn empty() -> Self {
        Self {
            classes: Classes {
                flags: &[],
                write_forms: &[],
                variadic_options: &[],
                pair_list_keywords: &[],
            },
            ordering: OrderingRules {
                orders: &[],
                #[allow(deprecated)]
                option_order: &[],
                sort_imports: false,
            },
            force_break_heads: &[],
            body_clause_heads: &[],
            tight_groups: &[],
            value_contexts: &[],
            header_binding_atoms: &[],
            break_if_children_above: &[],
            break_if_keyword_options_at_least: &[],
            hooks: None,
        }
    }

    fn is_forced_break_head(&self, head: &str) -> bool {
        self.force_break_heads.contains(&head)
    }

    fn is_body_clause_head(&self, head: &str) -> bool {
        self.body_clause_heads.contains(&head)
    }

    fn tight_group_of(&self, head: &str) -> Option<usize> {
        self.tight_groups
            .iter()
            .position(|group| group.contains(&head))
    }

    /// First value-context rule matching `(parent_head, keyword)`, with
    /// `"*"` wildcards. Exact matches are preferred over wildcard rows; among
    /// equal specificity the first table row wins.
    fn value_context(&self, parent_head: &str, keyword: &str) -> Option<&ValueContextRule> {
        let mut best: Option<(u8, &ValueContextRule)> = None;
        for rule in self.value_contexts {
            let head_ok = rule.parent_head == parent_head || rule.parent_head == "*";
            let kw_ok = rule.keyword == keyword || rule.keyword == "*";
            if !head_ok || !kw_ok {
                continue;
            }
            let specificity = u8::from(rule.parent_head != "*") + u8::from(rule.keyword != "*");
            if best.is_none_or(|(s, _)| specificity > s) {
                best = Some((specificity, rule));
            }
        }
        best.map(|(_, rule)| rule)
    }

    /// Configured leading binding-atom count (excluding the head) for `head`.
    fn header_binding_atoms(&self, head: &str) -> Option<usize> {
        self.header_binding_atoms
            .iter()
            .find(|(h, _)| *h == head)
            .map(|(_, n)| *n)
    }

    /// Configured direct-child break threshold `children > n` for `head`.
    fn children_above(&self, head: &str) -> Option<usize> {
        self.break_if_children_above
            .iter()
            .find(|(h, _)| *h == head)
            .map(|(_, n)| *n)
    }

    /// Configured keyword-option break threshold for `head`.
    fn keyword_options_at_least(&self, head: &str) -> Option<usize> {
        self.break_if_keyword_options_at_least
            .iter()
            .find(|(h, _)| *h == head)
            .map(|(_, n)| *n)
    }
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

/// Format `source` losslessly with the default dialect, config and tables.
///
/// Returns `None` only when [`FormatConfig::strict_errors`] is set and the
/// recovered tree contains an error node.
pub fn format_lossless(source: &str) -> Option<String> {
    format_lossless_with(
        source,
        &DialectConfig::default(),
        &FormatConfig::default(),
        &LangTables::default(),
    )
}

/// Format `source` with explicit dialect, config and consumer tables.
///
/// See [`format_lossless`] for the strict/lossless contract. Option reordering
/// re-attaches comments to the moved options, so interleaved comments are
/// preserved and follow their option rather than blocking the reorder.
pub fn format_lossless_with(
    source: &str,
    dialect: &DialectConfig,
    config: &FormatConfig,
    lang: &LangTables,
) -> Option<String> {
    let recovered = parse_recovering(source, dialect);

    if config.strict_errors && !recovered.errors.is_empty() {
        return None;
    }

    let line_index = LineIndex::new(source);
    let mut comments: Vec<CommentInfo> = recovered
        .comments
        .into_iter()
        .enumerate()
        .map(|(id, c)| CommentInfo::new(id, c, source, &line_index))
        .collect();
    comments.sort_by_key(|c| c.start);

    let mut top_items = collect_top_level(&recovered.nodes, &comments, &line_index);
    if lang.ordering.sort_imports {
        sort_import_runs(&mut top_items);
    }

    let mut printer = group::Printer {
        source,
        config,
        lang,
        lines: &line_index,
        comments: &comments,
        out: String::with_capacity(source.len()),
    };

    for (i, item) in top_items.iter().enumerate() {
        if i > 0 {
            let gap = top_level_blank_lines(&top_items[i - 1], item, config, lang);
            printer.push_newlines(1 + gap);
        }
        printer.print_top_item(item);
    }

    let mut out = printer.out;
    if config.trim_file_blank_lines {
        let trimmed = out.trim_matches(['\n', '\r']);
        out = trimmed.to_string();
    }
    if config.final_newline && !out.is_empty() && !out.ends_with('\n') {
        out.push_str(config.newline());
    }
    if !config.final_newline {
        while out.ends_with('\n') || out.ends_with('\r') {
            out.pop();
        }
    }
    if config.line_ending == LineEnding::CrLf {
        out = out.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Line helpers over the crate LineIndex (byte offsets; line numbers are 0-based)
// ---------------------------------------------------------------------------

fn line_of(lines: &LineIndex, byte: usize) -> usize {
    lines.position(byte.min(u32::MAX as usize) as u32).0 as usize
}

fn line_start(lines: &LineIndex, line: usize) -> usize {
    lines.offset(line as u32, 0) as usize
}

fn end_line_of(lines: &LineIndex, span: Span) -> usize {
    let start = span.start.byte as usize;
    let end = (span.end.byte as usize).saturating_sub(1).max(start);
    line_of(lines, end)
}

fn blank_lines_between(prev_end_line: usize, next_start_line: usize) -> usize {
    next_start_line
        .saturating_sub(prev_end_line)
        .saturating_sub(1)
}

// ---------------------------------------------------------------------------
// Comments
// ---------------------------------------------------------------------------

struct CommentInfo {
    id: usize,
    start: usize,
    start_line: usize,
    end_line: usize,
    kind: CommentKind,
    text: String,
    full_line: bool,
    divider: bool,
}

impl CommentInfo {
    fn new(id: usize, c: Comment, source: &str, lines: &LineIndex) -> Self {
        let start = c.span.start.byte as usize;
        let start_line = line_of(lines, start);
        let end_line = end_line_of(lines, c.span);
        let prefix = source
            .get(line_start(lines, start_line)..start)
            .unwrap_or("");
        let full_line = prefix.bytes().all(|b| b == b' ' || b == b'\t');
        let divider = c.kind == CommentKind::Line && is_divider_text(&c.text);
        let text = match c.kind {
            CommentKind::Line => format!(";{}", c.text),
            CommentKind::Block => format!("#|{}|#", c.text),
        };
        Self {
            id,
            start,
            start_line,
            end_line,
            kind: c.kind,
            text,
            full_line,
            divider,
        }
    }

    fn rendered(&self, trim_trailing: bool) -> &str {
        if trim_trailing {
            self.text.trim_end_matches([' ', '\t', '\r'])
        } else {
            &self.text
        }
    }
}

fn is_divider_text(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.len() >= 6 && trimmed.starts_with("---") && trimmed.ends_with("---")
}

fn comments_in_span(comments: &[CommentInfo], start: usize, end: usize) -> &[CommentInfo] {
    let lo = comments.partition_point(|c| c.start < start);
    let hi = comments.partition_point(|c| c.start < end);
    &comments[lo..hi]
}

fn comments_strictly_inside(comments: &[CommentInfo], span: Span) -> &[CommentInfo] {
    comments_in_span(
        comments,
        span.start.byte as usize + 1,
        span.end.byte as usize,
    )
}

fn has_breaking_comment(comments: &[CommentInfo], span: Span) -> bool {
    comments_strictly_inside(comments, span)
        .iter()
        .any(|c| c.kind == CommentKind::Line || c.full_line)
}

// ---------------------------------------------------------------------------
// Top-level items and import sorting
// ---------------------------------------------------------------------------

enum TopItem<'a> {
    Node {
        node: &'a Node,
        leading: Vec<usize>,
        trailing: Option<usize>,
        blank_lines_before: usize,
    },
    Comment {
        id: usize,
        blank_lines_before: usize,
    },
}

impl TopItem<'_> {
    fn blank_lines_before(&self) -> usize {
        match self {
            TopItem::Node {
                blank_lines_before, ..
            }
            | TopItem::Comment {
                blank_lines_before, ..
            } => *blank_lines_before,
        }
    }

    fn set_blank_lines_before(&mut self, value: usize) {
        match self {
            TopItem::Node {
                blank_lines_before, ..
            }
            | TopItem::Comment {
                blank_lines_before, ..
            } => {
                *blank_lines_before = value;
            }
        }
    }

    fn import_name(&self) -> Option<&str> {
        match self {
            TopItem::Node { node, .. } if first_symbol(node) == Some("import") => {
                node.as_list()?.get(1)?.as_symbol()
            }
            _ => None,
        }
    }

    fn head(&self) -> Option<&str> {
        match self {
            TopItem::Node { node, .. } => first_symbol(node),
            TopItem::Comment { .. } => None,
        }
    }
}

fn collect_top_level<'a>(
    nodes: &'a [Node],
    comments: &[CommentInfo],
    lines: &LineIndex,
) -> Vec<TopItem<'a>> {
    let mut items = Vec::with_capacity(nodes.len() + comments.len());
    let mut ci = 0usize;
    let mut prev_end_line: Option<usize> = None;
    let mut last_node_end_byte: Option<usize> = None;

    for node in nodes {
        let node_start = node.span.start.byte as usize;
        let node_start_line = line_of(lines, node_start);

        while ci < comments.len()
            && comments[ci].start < node_start
            && last_node_end_byte.is_some_and(|end| comments[ci].start < end)
        {
            ci += 1;
        }

        let mut pending: Vec<(usize, usize)> = Vec::new();
        while ci < comments.len() && comments[ci].start < node_start {
            let c = &comments[ci];
            if last_node_end_byte.is_some_and(|end| c.start < end) {
                ci += 1;
                continue;
            }
            if !c.full_line
                && let Some(last) = items.last_mut()
                && let TopItem::Node {
                    node: prev_node,
                    trailing,
                    ..
                } = last
                && trailing.is_none()
                && end_line_of(lines, prev_node.span) == c.start_line
            {
                *trailing = Some(c.id);
                prev_end_line = Some(c.end_line);
                ci += 1;
                continue;
            }
            let blank = prev_end_line
                .map(|p| blank_lines_between(p, c.start_line))
                .unwrap_or(0);
            pending.push((c.id, blank));
            prev_end_line = Some(c.end_line);
            ci += 1;
        }

        let gap_to_node = prev_end_line
            .map(|p| blank_lines_between(p, node_start_line))
            .unwrap_or(0);

        let mut attach_from = pending.len();
        if gap_to_node == 0 {
            while attach_from > 0 {
                let (cid, blank_before_c) = pending[attach_from - 1];
                if comments[cid].divider || blank_before_c > 0 {
                    break;
                }
                attach_from -= 1;
            }
        }

        for &(cid, blank) in &pending[..attach_from] {
            items.push(TopItem::Comment {
                id: cid,
                blank_lines_before: blank,
            });
        }

        let (leading, node_blank_before) = if attach_from < pending.len() {
            (
                pending[attach_from..].iter().map(|&(id, _)| id).collect(),
                pending[attach_from].1,
            )
        } else {
            (Vec::new(), gap_to_node)
        };

        prev_end_line = Some(end_line_of(lines, node.span));
        last_node_end_byte = Some(node.span.end.byte as usize);
        items.push(TopItem::Node {
            node,
            leading,
            trailing: None,
            blank_lines_before: node_blank_before,
        });
    }

    while ci < comments.len() {
        let c = &comments[ci];
        if last_node_end_byte.is_some_and(|end| c.start < end) {
            ci += 1;
            continue;
        }
        if !c.full_line
            && let Some(last) = items.last_mut()
            && let TopItem::Node {
                node: prev_node,
                trailing,
                ..
            } = last
            && trailing.is_none()
            && end_line_of(lines, prev_node.span) == c.start_line
        {
            *trailing = Some(c.id);
            prev_end_line = Some(c.end_line);
            ci += 1;
            continue;
        }
        let blank = prev_end_line
            .map(|p| blank_lines_between(p, c.start_line))
            .unwrap_or(0);
        items.push(TopItem::Comment {
            id: c.id,
            blank_lines_before: blank,
        });
        prev_end_line = Some(c.end_line);
        ci += 1;
    }

    items
}

fn sort_import_runs(items: &mut [TopItem<'_>]) {
    let mut i = 0;
    while i < items.len() {
        if items[i].import_name().is_some() {
            let start = i;
            i += 1;
            while i < items.len() {
                if items[i].import_name().is_none() || items[i].blank_lines_before() > 0 {
                    break;
                }
                i += 1;
            }
            let run_blank_before = items[start].blank_lines_before();
            items[start..i].sort_by(|a, b| {
                a.import_name()
                    .unwrap_or("")
                    .cmp(b.import_name().unwrap_or(""))
            });
            items[start].set_blank_lines_before(run_blank_before);
            for item in &mut items[start + 1..i] {
                item.set_blank_lines_before(0);
            }
        } else {
            i += 1;
        }
    }
}

fn top_level_blank_lines(
    prev: &TopItem<'_>,
    cur: &TopItem<'_>,
    config: &FormatConfig,
    lang: &LangTables,
) -> usize {
    let cur_blanks = cur.blank_lines_before();
    let detached_boundary = matches!(cur, TopItem::Comment { .. }) || cur_blanks > 1;

    if config.tight_adjacent_groups
        && !detached_boundary
        && let (Some(ph), Some(ch)) = (prev.head(), cur.head())
        && let (Some(pg), Some(cg)) = (lang.tight_group_of(ph), lang.tight_group_of(ch))
        && pg == cg
    {
        return 0;
    }

    if config.collapse_blank_lines {
        cur_blanks.min(1)
    } else {
        cur_blanks
    }
}

// ---------------------------------------------------------------------------
// AST predicates and small helpers
// ---------------------------------------------------------------------------

fn first_symbol(node: &Node) -> Option<&str> {
    node.as_list()?.first()?.as_symbol()
}

fn keyword_name(node: &Node) -> Option<&str> {
    match &node.expr {
        Expr::Atom(AtomKind::Keyword(k)) => Some(k.as_str()),
        _ => None,
    }
}

fn is_keyword(node: &Node) -> bool {
    keyword_name(node).is_some()
}

fn is_at_symbol(node: &Node) -> bool {
    node.as_symbol() == Some("@")
}

fn slice(source: &str, span: Span) -> &str {
    source
        .get(span.start.byte as usize..span.end.byte as usize)
        .unwrap_or("")
}

fn count_keyword_options(children: &[Node]) -> usize {
    children.iter().skip(1).filter(|c| is_keyword(c)).count()
}

/// Generic body-atom test for write/variadic forms. A child list that is not a
/// flat `keyword value` option pair is treated as body structure; consumers
/// with a specific body vocabulary supply it via their tables rather than the
/// generic crate hard-coding head names.
fn is_body_atom(node: &Node) -> bool {
    let Some(children) = node.as_list() else {
        return false;
    };
    if children.is_empty() {
        return false;
    }
    // A list whose first child is a keyword is an option/value group, not a
    // body clause.
    if is_keyword(&children[0]) {
        return false;
    }
    children.iter().skip(1).any(is_keyword) || children.len() > 2
}

fn write_has_body(lang: &LangTables, children: &[Node]) -> bool {
    let mut j = 2usize;
    while j < children.len() {
        if let Some(kw) = keyword_name(&children[j]) {
            j += 1;
            if lang.classes.is_flag(kw) {
                continue;
            }
            if lang.classes.is_variadic_option(kw) {
                while j < children.len() && !is_keyword(&children[j]) {
                    if is_body_atom(&children[j]) {
                        return true;
                    }
                    j += 1;
                }
                continue;
            }
            if j < children.len() {
                j += 1;
            }
        } else if is_body_atom(&children[j]) {
            return true;
        } else {
            j += 1;
        }
    }
    false
}
