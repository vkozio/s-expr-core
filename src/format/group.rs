//! Entry grouping, comment re-attachment and the width-aware list printer.
//!
//! Generic half of the formatter, ported from the `kozo-lang` formatter group
//! (`format_group.rs`, migrated from `kozo-ide`). All language-specific names
//! arrive through [`LangTables`]; this module carries no head or keyword
//! vocabulary of its own.

use super::*;
use crate::BracketKind;

// ---------------------------------------------------------------------------
// Entries
// ---------------------------------------------------------------------------

/// One logical item in an option/body run. Keyword/value pairs are two nodes,
/// bare flags one node, variadic options a keyword plus several value nodes,
/// and `@tag expr` pairs two nodes.
#[derive(Clone)]
enum Entry {
    Single(usize),
    Flag(usize),
    KwVal { kw: usize, val: usize },
    Variadic { kw: usize, vals: Vec<usize> },
    Tag { at: usize, expr: usize },
}

impl Entry {
    fn first_idx(&self) -> usize {
        match *self {
            Entry::Single(i)
            | Entry::Flag(i)
            | Entry::KwVal { kw: i, .. }
            | Entry::Variadic { kw: i, .. }
            | Entry::Tag { at: i, .. } => i,
        }
    }

    fn last_idx(&self) -> usize {
        match self {
            Entry::Single(i) | Entry::Flag(i) => *i,
            Entry::KwVal { val, .. } => *val,
            Entry::Variadic { kw, vals } => vals.last().copied().unwrap_or(*kw),
            Entry::Tag { expr, .. } => *expr,
        }
    }

    fn sort_key<'a>(&self, children: &'a [Node]) -> Option<&'a str> {
        match *self {
            Entry::Flag(i) | Entry::KwVal { kw: i, .. } | Entry::Variadic { kw: i, .. } => {
                keyword_name(&children[i])
            }
            Entry::Single(_) | Entry::Tag { .. } => None,
        }
    }
}

/// Source text of an atom node, or `None` for lists/errors. Keywords include
/// their leading colon; parameters include their prefix.
fn atom_text(node: &Node) -> Option<&str> {
    match &node.expr {
        Expr::Atom(
            AtomKind::Symbol(s)
            | AtomKind::Word(s)
            | AtomKind::Keyword(s)
            | AtomKind::Parameter(s)
            | AtomKind::String(s),
        ) => Some(s.as_str()),
        _ => None,
    }
}

/// Whether the source of a list node has a physical line break between its
/// first and last child. Marks an author's explicit multi-line value mode.
fn source_has_line_break_between_children(source: &str, node: &Node) -> bool {
    let Some(children) = node.as_list() else {
        return false;
    };
    if children.len() < 2 {
        return false;
    }
    let first = children.first().expect("checked len").span.end.byte as usize;
    let last = children.last().expect("checked len").span.start.byte as usize;
    if last <= first || first >= source.len() || last > source.len() {
        return false;
    }
    source[first..last].contains('\n')
}

/// A value list is an anonymous list whose first child is itself a list:
/// `((a int) (b int))` is the value of `:columns`, unlike a named form
/// `(relation ...)` whose first child is the head symbol.
fn is_anonymous_value_list(node: &Node) -> bool {
    node.as_list()
        .and_then(|c| c.first())
        .is_some_and(|first| first.as_list().is_some())
}

/// Index range of bulk tuple rows in a write form's children, if the form is
/// a bulk write head. Rows are square-bracket list nodes appearing after the
/// head symbol and its optional relation/source atom, at the top level of the
/// option run. Returns `(header_end, row_indices)` where `header_end` is the
/// child index just past the `(verb relation)` header and `row_indices` lists
/// every square row in source order.
///
/// Recognition is restricted to write heads: a square list used as a plain
/// value (`:v [1 2 3]`) keeps generic list rules. The scan is pair-aware: a
/// non-flag keyword consumes one following value child, so a square list in
/// value position is never counted as a row. Named keyword pairs and
/// `:require`/`:tag` entries are not rows; they stay on the header line or
/// after the rows without being dropped or reordered, so mixed invalid input
/// remains lossless.
fn bulk_write_rows(
    lang: &LangTables,
    head: &str,
    children: &[Node],
) -> Option<(usize, Vec<usize>)> {
    if !lang.classes.is_write_form(head) {
        return None;
    }
    // Header: head symbol plus one optional simple relation/source atom. A
    // keyword or a compound second child starts the option/row run.
    let mut header_end = 1usize;
    if children.len() >= 2 && !is_keyword(&children[1]) && children[1].as_list().is_none() {
        header_end = 2;
    }

    // Pair-aware scan: a non-flag keyword consumes the next child as its
    // value, so a square list in value position (`:v [1 2]`) is aligned with
    // its keyword and never counted as a bulk row.
    let mut rows = Vec::new();
    let mut j = header_end;
    while j < children.len() {
        if let Some(kw) = keyword_name(&children[j])
            && !lang.classes.is_flag(kw)
            && j + 1 < children.len()
        {
            j += 2;
            continue;
        }
        if children[j].kind() == Some(BracketKind::Square) {
            rows.push(j);
        }
        j += 1;
    }
    if rows.is_empty() {
        return None;
    }
    Some((header_end, rows))
}

/// Evaluate a consumer value-context break policy against a value node.
fn value_break_for(rule: &ValueBreak, val: &Node) -> bool {
    let Some(children) = val.as_list() else {
        return false;
    };
    let n = children.len();
    match rule {
        ValueBreak::Auto | ValueBreak::Never => false,
        ValueBreak::AlwaysNonEmpty => n > 0,
        ValueBreak::ChildrenAtLeast(k) => n >= *k,
        ValueBreak::ChildrenMoreThan(k) => n > *k,
        // Width, comment and source-line preservation are handled by the
        // generic multiline analysis, not by child count.
        ValueBreak::FitOrPreserveLines => false,
    }
}

/// Count positional body clauses in a rule/query-like form.
///
/// Children after the head symbol are a run of header keyword options
/// (`:flag`, `:key value`) followed by positional list clauses. Keyword
/// options and one value node are skipped; bare atoms (the form name, a rule
/// reference such as `r.0`) are not clauses; each remaining direct list child
/// is one clause.
///
/// Limitation: a variadic option with several list-shaped values before the
/// body is not grouped by arity here. This does not occur for rule/query
/// heads in the supported presets; such values would be counted as clauses.
fn count_body_clauses(children: &[Node]) -> usize {
    let mut count = 0usize;
    let mut j = 1usize; // skip head symbol
    while j < children.len() {
        if keyword_name(&children[j]).is_some() {
            j += 1; // keyword
            // A flag is followed by another keyword or by a clause; only an
            // actual value node is consumed.
            if j < children.len() && keyword_name(&children[j]).is_none() {
                j += 1; // one option value
            }
            continue;
        }
        if children[j].as_list().is_some() {
            count += 1;
        }
        j += 1;
    }
    count
}

/// Default number of leading children that form a list header: the head
/// symbol plus one optional simple binding/source atom. A keyword or a
/// compound second child starts the option/body run, so the header is one
/// token. Empty lists have a zero-length header.
fn default_header_end(children: &[Node]) -> usize {
    if children.is_empty() {
        return 0;
    }
    let mut end = 1usize;
    if children.len() >= 2 && !is_keyword(&children[1]) && children[1].as_list().is_none() {
        end = 2;
    }
    end
}

/// Group `children[start..]` into entries. `head` is the list's first symbol
/// and drives write-form/variadic handling and per-head option ordering.
fn build_entries(lang: &LangTables, head: &str, children: &[Node], start: usize) -> Vec<Entry> {
    let mut entries = Vec::new();
    let is_write = lang.classes.is_write_form(head);
    let mut j = start;
    let mut in_body = false;

    while j < children.len() {
        let child = &children[j];

        if !in_body && let Some(kw) = keyword_name(child) {
            if lang.classes.is_flag(kw) {
                entries.push(Entry::Flag(j));
                j += 1;
                continue;
            }
            if is_write && lang.classes.is_variadic_option(kw) {
                let kw_idx = j;
                j += 1;
                let mut vals = Vec::new();
                while j < children.len() && !is_keyword(&children[j]) {
                    if is_body_atom(&children[j]) {
                        in_body = true;
                        break;
                    }
                    vals.push(j);
                    j += 1;
                }
                entries.push(Entry::Variadic { kw: kw_idx, vals });
                continue;
            }
            if j + 1 < children.len() {
                entries.push(Entry::KwVal { kw: j, val: j + 1 });
                j += 2;
                continue;
            }
            entries.push(Entry::Flag(j));
            j += 1;
            continue;
        }

        if is_at_symbol(child) && j + 1 < children.len() {
            entries.push(Entry::Tag { at: j, expr: j + 1 });
            j += 2;
            continue;
        }

        if is_write && is_body_atom(child) {
            in_body = true;
        }
        entries.push(Entry::Single(j));
        j += 1;
    }

    if let Some(spec) = lang.ordering.order_for(head) {
        sort_entries_by(&mut entries, children, &spec);
    }

    entries
}

fn sort_entries_by(entries: &mut [Entry], children: &[Node], spec: &OrderSpec) {
    if spec.known.is_empty() && spec.missing_order != MissingOrder::Alphabetic {
        return;
    }
    order_entries(entries, |entry| entry.sort_key(children), spec);
}

// ---------------------------------------------------------------------------
// Printer
// ---------------------------------------------------------------------------

pub(super) struct Printer<'a> {
    pub(super) source: &'a str,
    pub(super) config: &'a FormatConfig,
    pub(super) lang: &'a LangTables,
    pub(super) lines: &'a LineIndex,
    pub(super) comments: &'a [CommentInfo],
    pub(super) out: String,
}

impl<'a> Printer<'a> {
    fn push_indent(&mut self, depth: usize) {
        for _ in 0..self.config.indent_width * depth {
            self.out.push(' ');
        }
    }

    pub(super) fn push_newlines(&mut self, count: usize) {
        let nl = self.config.newline();
        for _ in 0..count {
            self.out.push_str(nl);
        }
    }

    fn current_col(&self) -> usize {
        self.out
            .rsplit('\n')
            .next()
            .map(|l| l.trim_end_matches('\r').chars().count())
            .unwrap_or(0)
    }

    fn print_comment_inline(&mut self, id: usize) {
        self.out.push(' ');
        self.out
            .push_str(self.comments[id].rendered(self.config.trim_trailing_whitespace));
    }

    fn print_comment_line(&mut self, id: usize, depth: usize) {
        self.push_indent(depth);
        self.out
            .push_str(self.comments[id].rendered(self.config.trim_trailing_whitespace));
    }

    pub(super) fn print_top_item(&mut self, item: &TopItem<'_>) {
        match item {
            TopItem::Comment { id, .. } => self.print_comment_line(*id, 0),
            TopItem::Node {
                node,
                leading,
                trailing,
                ..
            } => {
                for &cid in leading {
                    self.print_comment_line(cid, 0);
                    self.push_newlines(1);
                }
                self.print_node(node, 0);
                if let Some(cid) = trailing {
                    self.print_comment_inline(*cid);
                }
            }
        }
    }

    /// Build the read-only layout context for a list node.
    fn layout_ctx<'b>(&self, node: &'b Node, children: &'b [Node]) -> LayoutCtx<'b>
    where
        'a: 'b,
    {
        let head = first_symbol(node).unwrap_or("");
        let header_end = default_header_end(children);
        LayoutCtx {
            head,
            node,
            children,
            header_end,
            lang: self.lang,
            config: self.config,
        }
    }

    /// Decide whether `node` must break onto multiple lines. This is the
    /// generic, data-driven version of the reference printer's per-language
    /// head rules: breaking comments, consumer forced-break heads, heads with
    /// a configured option order, write forms with a body, a high option
    /// count, or a forced break in any descendant. A consumer
    /// [`LayoutHooks::break_decision`] may force a break or force flat; a hard
    /// width overflow still breaks later in the printer.
    fn must_be_multiline(&self, node: &Node) -> bool {
        let Some(children) = node.as_list() else {
            return false;
        };

        let ctx = self.layout_ctx(node, children);
        let head = ctx.head;

        if let Some(hooks) = self.lang.hooks {
            match hooks.break_decision(&ctx) {
                BreakRule::ForceMultiLine => return true,
                BreakRule::ForceFlat => return false,
                BreakRule::Auto => {}
            }
        }

        // Clean write data (A4): a write head with no consumer-marked explicit
        // body clause never breaks by width, trailing comment length, option
        // count, child count or descendant structure. A line comment anywhere
        // inside the node span physically requires a line break: a `;`
        // comment runs to end of line, so flattening the form would comment
        // out following tokens or the closing delimiter. Such comments take
        // the multiline path, which attaches them losslessly. A comment after
        // the closing delimiter is outside the node span and stays on the flat
        // line. An explicit Body hook decision is handled below and also
        // breaks.
        let clean_write = self.lang.classes.is_write_form(head)
            && !self.write_form_has_explicit_body(head, children);
        if clean_write {
            if self.write_value_has_author_break(children) {
                // A value the author already laid out across lines keeps its
                // own vertical rendering, which makes the enclosing form
                // multiline as well.
                return true;
            }
            if !has_breaking_comment(self.comments, node.span) {
                // No comment physically requires a newline: clean write data
                // stays flat regardless of width, option/child count or
                // descendant structure (A4, A5). A trailing comment after the
                // closing delimiter is outside the node span and also stays
                // flat via the top-item printer.
                return false;
            }
            // A line/full-line comment inside the form has form content after
            // it (or precedes the closing delimiter on its own line). A `;`
            // comment runs to end-of-line, so collapsing the form flat would
            // swallow following tokens or misplace the close paren. Fall
            // through to the generic comment/entry logic, which selects the
            // multiline entry renderer and attaches the comment losslessly.
        }

        if has_breaking_comment(self.comments, node.span) {
            return true;
        }

        // Anonymous value list (`:columns ((a int) (b int))`): preserve an
        // explicit multi-line source layout or a trailing comment by breaking
        // the value vertically. The vertical value renderer keeps the breaks,
        // so this is idempotent, unlike breaking only the enclosing named form.
        if is_anonymous_value_list(node)
            && (source_has_line_break_between_children(self.source, node)
                || has_breaking_comment(self.comments, node.span))
        {
            return true;
        }

        if self.lang.is_forced_break_head(head) {
            return true;
        }
        // Body-clause heads (rule/query-like forms): keyword/value options are
        // header options; positional list children are body clauses. More than
        // one clause flows vertically, one short clause may hang.
        if self.lang.is_body_clause_head(head) && count_body_clauses(children) > 1 {
            return true;
        }
        // Ordering and layout are independent: having a canonical option order
        // sorts options but does not force a short form onto multiple lines.
        // Write forms stay compact unless a consumer hook explicitly marks a
        // child list as a body clause; the generic structural guess is not a
        // forced break, because ordinary option/value pairs can resemble body
        // atoms in mass-insert forms.
        if self.lang.classes.is_write_form(head)
            && self.write_form_has_explicit_body(head, children)
        {
            return true;
        }
        // Author line breaks between options are preserved for non-write
        // declarative forms (A8): once the author laid the header/options across
        // lines, the form stays multiline even when it would fit. Write data is
        // exempt (handled above); body-clause and forced heads already break.
        // Scope: only forms with a configured OrderSpec, plus body-clause and
        // forced-break heads, so a plain call the author happened to wrap keeps
        // today's fit behavior.
        if self.preserve_author_breaks(head) && self.source_break_after_header(node, children) {
            return true;
        }
        if let Some(n) = self.lang.keyword_options_at_least(head) {
            if count_keyword_options(children) >= n {
                return true;
            }
        } else if count_keyword_options(children) >= DEFAULT_BREAK_THRESHOLD {
            return true;
        }
        if let Some(n) = self.lang.children_above(head)
            && children.len() > n
        {
            return true;
        }

        // Propagate forced multi-line from descendants, stepping by pairs for
        // value-taking options so a value list is checked in its own right.
        let mut j = 0;
        while j < children.len() {
            if let Some(kw) = keyword_name(&children[j])
                && !self.lang.classes.is_flag(kw)
                && j + 1 < children.len()
            {
                let val = &children[j + 1];
                // A pair-list value is structural: force the enclosing form
                // onto multiple lines even when the flat rendering would fit.
                if self.lang.classes.is_pair_list_keyword(kw) && val.as_list().is_some() {
                    return true;
                }
                // Consumer value-context break policy for this option value.
                if let Some(rule) = self.lang.value_context(head, kw)
                    && value_break_for(&rule.break_rule, val)
                {
                    return true;
                }
                // A line comment inside the value list is a lossless, stable
                // trigger: it survives rendering, so the enclosing form breaks
                // on every pass and output stays idempotent. Physical source
                // line breaks without a comment are intentionally not used:
                // the generic value renderer would collapse them to a flat
                // value inside a multi-line parent, lose the trigger, and make
                // the next pass collapse the form. Preserve-lines needs the
                // vertical per-child value renderer (printer-sink work);
                // FitOrPreserveLines is currently count-free width/comment
                // breaking.
                if val.as_list().is_some() && has_breaking_comment(self.comments, val.span) {
                    return true;
                }
                if self.must_be_multiline(val) {
                    return true;
                }
                j += 2;
            } else {
                if self.must_be_multiline(&children[j]) {
                    return true;
                }
                j += 1;
            }
        }
        false
    }

    /// Whether a write form contains a body clause that a consumer hook
    /// explicitly marked as [`ClauseBody::Body`].
    ///
    /// Unlike [`Self::write_form_has_body`], the generic structural guess
    /// ([`ClauseBody::Generic`] / [`is_body_atom`]) does NOT force a break.
    /// Mass-insert forms such as `(src :k :v)` can look like body atoms but
    /// should stay compact; only an explicit consumer decision breaks them.
    /// With no hook at all this is always false.
    fn write_form_has_explicit_body(&self, head: &str, children: &[Node]) -> bool {
        let Some(hooks) = self.lang.hooks else {
            return false;
        };

        let explicit = |n: &Node| -> bool {
            let clause_head = first_symbol(n).or_else(|| atom_text(n)).unwrap_or("");
            matches!(hooks.write_body_clause(head, clause_head), ClauseBody::Body)
        };

        let mut j = 2usize;
        while j < children.len() {
            if let Some(kw) = keyword_name(&children[j]) {
                j += 1;
                if self.lang.classes.is_flag(kw) {
                    continue;
                }
                if self.lang.classes.is_variadic_option(kw) {
                    while j < children.len() && !is_keyword(&children[j]) {
                        if explicit(&children[j]) {
                            return true;
                        }
                        j += 1;
                    }
                    continue;
                }
                if j < children.len() {
                    j += 1;
                }
            } else {
                if explicit(&children[j]) {
                    return true;
                }
                j += 1;
            }
        }
        false
    }

    /// Whether any value inside a clean write form was already laid out across
    /// lines by the author. This is the one descendant break that A4 preserves:
    /// the enclosing write form stays compact as a form, but a value the author
    /// broke keeps its own vertical rendering. The trigger is stable and
    /// idempotent because vertical output preserves the inter-child line break.
    ///
    /// Keyword option values and square tuple rows are both inspected. A
    /// physical line break between the value's children, or a line comment
    /// inside the value, counts; ordinary width overflow does not.
    fn write_value_has_author_break(&self, children: &[Node]) -> bool {
        let mut j = 0usize;
        while j < children.len() {
            if keyword_name(&children[j]).is_some()
                && !self
                    .lang
                    .classes
                    .is_flag(keyword_name(&children[j]).unwrap_or(""))
                && j + 1 < children.len()
            {
                let val = &children[j + 1];
                if self.node_preserves_lines(val) {
                    return true;
                }
                j += 2;
            } else {
                if self.node_preserves_lines(&children[j]) {
                    return true;
                }
                j += 1;
            }
        }
        false
    }

    /// Whether a list value node uses the preserve-lines vertical strategy:
    /// the author placed a physical line break between its children, or a line
    /// comment sits inside it. Mirrors the anonymous-value-list trigger but is
    /// not restricted to anonymous lists, because write-form tuple rows and
    /// option values are bracket/paren lists of any shape.
    fn node_preserves_lines(&self, node: &Node) -> bool {
        if node.as_list().is_none() {
            return false;
        }
        source_has_line_break_between_children(self.source, node)
            || has_breaking_comment(self.comments, node.span)
    }

    /// Whether author line breaks between options should be preserved for
    /// `head` (A8). Write forms are exempt and handled by the clean-write path.
    /// The scope is deliberately limited so a plain call the author happened to
    /// wrap keeps today's fit behavior: only heads with a configured
    /// [`OrderSpec`], body-clause heads and forced-break heads preserve an
    /// author's multiline option layout.
    fn preserve_author_breaks(&self, head: &str) -> bool {
        self.lang.ordering.order_for(head).is_some()
            || self.lang.is_body_clause_head(head)
            || self.lang.is_forced_break_head(head)
    }

    /// Whether the source text of `node` contains a physical line break between
    /// the end of its header children and the end of the list — i.e. the author
    /// put an option/body child on a later line than the header. The header is
    /// resolved with the same default heuristic as the multiline printer.
    fn source_break_after_header(&self, node: &Node, children: &[Node]) -> bool {
        let header_end = default_header_end(children).max(1);
        let Some(last_header) = children.get(header_end.saturating_sub(1)) else {
            return false;
        };
        let start = last_header.span.end.byte as usize;
        let end = node.span.end.byte as usize;
        if end <= start || start >= self.source.len() || end > self.source.len() {
            return false;
        }
        self.source[start..end].contains('\n')
    }

    /// Whether some reason other than the option-count threshold forces this
    /// form multiline. Mirrors the hard checks in `must_be_multiline`:
    /// consumer hooks, breaking comments, anonymous value lists with author
    /// breaks, forced-break and body-clause heads, explicit write bodies,
    /// author breaks between options, child-count limits, and descendant
    /// forced breaks. The count check itself is excluded: it is the soft
    /// hint the caller may still render flat when the form fits.
    fn has_hard_break_reason(&self, node: &Node, children: &[Node], head: &str) -> bool {
        if let Some(hooks) = self.lang.hooks
            && matches!(
                hooks.break_decision(&self.layout_ctx(node, children)),
                BreakRule::ForceMultiLine
            )
        {
            return true;
        }
        if self.lang.classes.is_write_form(head)
            && self.write_form_has_explicit_body(head, children)
        {
            return true;
        }
        if has_breaking_comment(self.comments, node.span) {
            return true;
        }
        if is_anonymous_value_list(node)
            && (source_has_line_break_between_children(self.source, node)
                || has_breaking_comment(self.comments, node.span))
        {
            return true;
        }
        if self.lang.is_forced_break_head(head) {
            return true;
        }
        if self.lang.is_body_clause_head(head) && count_body_clauses(children) > 1 {
            return true;
        }
        if self.preserve_author_breaks(head) && self.source_break_after_header(node, children) {
            return true;
        }
        if let Some(n) = self.lang.children_above(head)
            && children.len() > n
        {
            return true;
        }
        let mut j = 0;
        while j < children.len() {
            if let Some(kw) = keyword_name(&children[j])
                && !self.lang.classes.is_flag(kw)
                && j + 1 < children.len()
            {
                if self.must_be_multiline(&children[j + 1]) {
                    return true;
                }
                j += 2;
            } else {
                if self.must_be_multiline(&children[j]) {
                    return true;
                }
                j += 1;
            }
        }
        false
    }

    /// Whether a write form contains a body clause.
    ///
    /// Without a hook this is the generic structural detection. With a hook,
    /// each candidate clause is first offered to the consumer, which may
    /// force it as body, suppress the generic guess, or leave it generic. The
    /// option/value and variadic traversal mirrors the generic walker so body
    /// clauses inside a variadic value are still reached.
    #[allow(dead_code)]
    fn write_form_has_body(&self, head: &str, children: &[Node]) -> bool {
        let Some(hooks) = self.lang.hooks else {
            return write_has_body(self.lang, children);
        };

        let classify = |n: &Node| -> bool {
            let clause_head = first_symbol(n).or_else(|| atom_text(n)).unwrap_or("");
            match hooks.write_body_clause(head, clause_head) {
                ClauseBody::Body => true,
                ClauseBody::NotBody => false,
                ClauseBody::Generic => is_body_atom(n),
            }
        };

        let mut j = 2usize;
        while j < children.len() {
            if let Some(kw) = keyword_name(&children[j]) {
                j += 1;
                if self.lang.classes.is_flag(kw) {
                    continue;
                }
                if self.lang.classes.is_variadic_option(kw) {
                    while j < children.len() && !is_keyword(&children[j]) {
                        if classify(&children[j]) {
                            return true;
                        }
                        j += 1;
                    }
                    continue;
                }
                if j < children.len() {
                    j += 1;
                }
            } else {
                if classify(&children[j]) {
                    return true;
                }
                j += 1;
            }
        }
        false
    }

    fn render_flat(&self, node: &Node) -> String {
        let mut s = String::new();
        self.render_flat_into(node, &mut s);
        s
    }

    fn render_flat_into(&self, node: &Node, out: &mut String) {
        match &node.expr {
            Expr::Atom(_) => out.push_str(slice(self.source, node.span)),
            Expr::Error(t) => out.push_str(t),
            Expr::List(kind, children) => {
                let open = (*kind).open_char();
                let close = (*kind).close_char();
                out.push(open);
                let inner = comments_strictly_inside(self.comments, node.span);
                let mut ci = 0usize;
                for (i, child) in children.iter().enumerate() {
                    while ci < inner.len() && inner[ci].start < child.span.start.byte as usize {
                        if i > 0 {
                            out.push(' ');
                        }
                        out.push_str(inner[ci].rendered(self.config.trim_trailing_whitespace));
                        ci += 1;
                    }
                    if i > 0 {
                        out.push(' ');
                    }
                    self.render_flat_into(child, out);
                    ci = inner.partition_point(|c| c.start < child.span.end.byte as usize);
                }
                while ci < inner.len() {
                    if !children.is_empty() || ci > 0 {
                        out.push(' ');
                    }
                    out.push_str(inner[ci].rendered(self.config.trim_trailing_whitespace));
                    ci += 1;
                }
                out.push(close);
            }
        }
    }

    fn fits_current_line(&self, text: &str) -> bool {
        if self.config.max_width == 0 {
            return true;
        }
        self.current_col() + text.chars().count() <= self.config.max_width
    }

    fn print_node(&mut self, node: &Node, depth: usize) {
        self.push_indent(depth);
        self.print_attached(node, depth);
    }

    fn print_attached(&mut self, node: &Node, depth: usize) {
        match &node.expr {
            Expr::Atom(_) => self.out.push_str(slice(self.source, node.span)),
            Expr::Error(t) => self.out.push_str(t),
            Expr::List(_, children) => {
                let head = first_symbol(node).unwrap_or("");
                let is_clean_write = self.lang.classes.is_write_form(head)
                    && !self.write_form_has_explicit_body(head, children);

                // Bulk write rows (A2, A3, A4): a clean write head with two or
                // more square tuple rows prints the `(verb relation` header
                // line, one row per line, then trailing named entries. Rows are
                // never wrapped, however long. This fires before the flat gate;
                // a breaking comment inside the form still routes through
                // `must_be_multiline` first so the comment attaches losslessly
                // via the bulk printer below rather than being swallowed by a
                // flat rendering.
                if is_clean_write
                    && !has_breaking_comment(self.comments, node.span)
                    && let Some((header_end, rows)) = bulk_write_rows(self.lang, head, children)
                    && rows.len() >= 2
                {
                    self.print_bulk_write(node, children, depth, header_end, &rows);
                    return;
                }

                // The option-count threshold is a breaking hint, not a mandate:
                // a short form that fits renders flat (sorted when ordered)
                // regardless of how many options it carries. The threshold
                // only withholds the flat rendering when the flat text would
                // overflow the width. Every other must_be_multiline reason —
                // hooks, breaking comments, author breaks between options
                // (A8), forced heads, body clauses, descendant breaks — stays
                // a hard multiline decision and is never masked by the count.
                let threshold_hit = {
                    let limit = self
                        .lang
                        .keyword_options_at_least(head)
                        .unwrap_or(DEFAULT_BREAK_THRESHOLD);
                    count_keyword_options(children) >= limit
                };
                let hard_multi = self.must_be_multiline(node)
                    && !(threshold_hit && !self.has_hard_break_reason(node, children, head));
                if !hard_multi {
                    // Ordered non-write forms render flat with options in
                    // canonical order (A7). Write heads and forms without an
                    // OrderSpec return None and use source-order flat rendering.
                    // A threshold-only hit still renders flat here when it fits.
                    if let Some(sorted) = self.render_flat_sorted(node, children)
                        && (!threshold_hit || self.fits_current_line(&sorted))
                    {
                        self.out.push_str(&sorted);
                        return;
                    }
                    let flat = self.render_flat(node);
                    // Clean write data never breaks by width (A4): skip the
                    // fits gate and always take the flat branch. A full-line
                    // comment or an author-broken value already forced
                    // hard_multi above and is handled by the vertical paths.
                    if is_clean_write || self.fits_current_line(&flat) {
                        self.out.push_str(&flat);
                        return;
                    }
                }
                // A bulk form whose comments forced multiline above still
                // prints through the bulk printer so rows stay one per line
                // and comments attach to their units losslessly.
                if is_clean_write
                    && let Some((header_end, rows)) = bulk_write_rows(self.lang, head, children)
                    && rows.len() >= 2
                {
                    self.print_bulk_write(node, children, depth, header_end, &rows);
                    return;
                }
                // Anonymous value lists (`:columns ((a int) (b int))`) use the
                // composable one-item-per-line value strategy, not the named
                // form header/entry strategy. This is what keeps an explicit
                // multi-line value or a trailing child comment stable.
                if is_anonymous_value_list(node) {
                    self.print_value_vertical(node, children, depth);
                } else {
                    self.print_list_multiline(node, children, depth);
                }
            }
        }
    }

    /// Print a bulk write form (A2/A3): the `(verb relation)` header stays on
    /// the header line, then every square tuple row prints on its own indented
    /// line, and any named entries (`:require`, `:tag`, pairs, flags) print after
    /// the rows in source order, one grouped entry per line.
    ///
    /// Mixed square rows and named pairs are invalid parser input, but the
    /// formatter is lossless: no child is dropped or reordered. Interspersed
    /// named entries print on their own lines at the same indent, in their
    /// original position relative to the rows. A row is rendered flat with its
    /// own bracket characters and is never wrapped, however long.
    ///
    /// Comments are attached to row/entry units through the same
    /// `attach_comments_to_entries` path as the generic multiline printer:
    /// trailing comments stay on their unit's line, standalone comments print
    /// on their own line before their unit, and comments after the last unit
    /// print as footer lines. Comments strictly inside a child (for example
    /// inside a row) are rendered by `render_flat` of that child.
    fn print_bulk_write(
        &mut self,
        node: &Node,
        children: &[Node],
        depth: usize,
        header_end: usize,
        rows: &[usize],
    ) {
        let body_depth = depth + 1;
        let (open, close) = match &node.expr {
            Expr::List(kind, _) => ((*kind).open_char(), (*kind).close_char()),
            _ => ('(', ')'),
        };
        let inner = comments_strictly_inside(self.comments, node.span);
        let row_set: std::collections::HashSet<usize> = rows.iter().copied().collect();

        // Group the post-header children into print units in source order: one
        // unit per row, and one unit per named entry (keyword plus its value,
        // or a bare child). Unit `first`/`last` are child indices so the shared
        // comment attachment sees the same spans as the entry printer.
        #[derive(Clone, Copy)]
        enum Unit {
            Row(usize),
            Named { first: usize, last: usize },
        }

        // Header line: verb, relation and any leading children before the first
        // row (there are normally none beyond the relation atom).
        let first_row = rows.first().copied().unwrap_or(header_end);
        let header_stop = first_row.max(header_end);

        let mut units: Vec<Unit> = Vec::new();
        let mut idx = header_stop;
        while idx < children.len() {
            if row_set.contains(&idx) {
                units.push(Unit::Row(idx));
                idx += 1;
                continue;
            }
            let kw = keyword_name(&children[idx]);
            let takes_value = kw.is_some_and(|name| !self.lang.classes.is_flag(name));
            if takes_value
                && idx + 1 < children.len()
                && children[idx + 1].kind() != Some(BracketKind::Square)
                && keyword_name(&children[idx + 1]).is_none()
            {
                units.push(Unit::Named {
                    first: idx,
                    last: idx + 1,
                });
                idx += 2;
                continue;
            }
            units.push(Unit::Named {
                first: idx,
                last: idx,
            });
            idx += 1;
        }

        // Attach comments to units by source position, reusing the entry
        // machinery: build stand-in entries whose `first_idx`/`last_idx` are
        // the unit's real child indices (so trailing comments attach to the
        // unit's last child), and treat header-region comments as used,
        // exactly as `print_list_multiline` does.
        let mut used = vec![false; inner.len()];
        for child in &children[..header_stop] {
            for (ci, c) in inner.iter().enumerate() {
                if c.start >= child.span.start.byte as usize
                    && c.start < child.span.end.byte as usize
                {
                    used[ci] = true;
                }
            }
        }
        let entries: Vec<Entry> = units
            .iter()
            .map(|u| match u {
                Unit::Row(i) => Entry::Single(*i),
                Unit::Named { first, last } if first != last => Entry::KwVal {
                    kw: *first,
                    val: *last,
                },
                Unit::Named { first, .. } => Entry::Single(*first),
            })
            .collect();
        let attached = if entries.is_empty() {
            EntryComments {
                leading: Vec::new(),
                trailing: Vec::new(),
                footer: inner
                    .iter()
                    .enumerate()
                    .filter(|(ci, _)| !used[*ci])
                    .map(|(_, c)| c.id)
                    .collect(),
            }
        } else {
            attach_comments_to_entries(&entries, children, inner, &used, self.lines)
        };

        self.out.push(open);
        for (i, child) in children[..header_stop].iter().enumerate() {
            if i > 0 {
                self.out.push(' ');
            }
            let text = self.render_flat(child);
            self.out.push_str(&text);
        }

        for (ui, unit) in units.iter().enumerate() {
            for &cid in &attached.leading[ui] {
                self.push_newlines(1);
                self.print_comment_line(cid, body_depth);
            }
            self.push_newlines(1);
            self.push_indent(body_depth);
            match *unit {
                Unit::Row(i) => {
                    // A row with an internal comment or an author line break
                    // keeps its own vertical per-child rendering at this depth;
                    // flat rendering would put a `;` comment before the
                    // closing bracket on the same line and comment it out.
                    let row = &children[i];
                    if let Some(row_children) = row.as_list()
                        && (has_breaking_comment(self.comments, row.span)
                            || source_has_line_break_between_children(self.source, row))
                    {
                        self.print_value_vertical(row, row_children, body_depth);
                    } else {
                        let text = self.render_flat(row);
                        self.out.push_str(&text);
                    }
                }
                Unit::Named { first, last } => {
                    for (offset, child) in children[first..=last].iter().enumerate() {
                        if offset > 0 {
                            self.out.push(' ');
                        }
                        let text = self.render_flat(child);
                        self.out.push_str(&text);
                    }
                }
            }
            let is_last = ui + 1 == units.len();
            if let Some(cid) = attached.trailing[ui]
                && !(is_last && footer_will_move_trailing(&attached, ui))
            {
                self.print_comment_inline(cid);
            }
        }

        // A trailing comment on the last unit cannot share its line with the
        // closing bracket: the bracket would be commented out. Move that
        // comment to the footer so it prints exactly once, on its own line.
        let mut footer: Vec<usize> = attached.footer.clone();
        let last_trailing = if units.is_empty() {
            None
        } else {
            attached.trailing[units.len() - 1]
        };
        if let Some(cid) = last_trailing {
            if !footer.contains(&cid) {
                footer.push(cid);
            }
        }
        // The closing bracket stays on the last unit's line (Example 3). A
        // footer comment or a moved last-trailing comment puts it on its own
        // following line at `depth` instead.
        if footer.is_empty() {
            self.out.push(close);
        } else {
            for &cid in &footer {
                self.push_newlines(1);
                self.print_comment_line(cid, body_depth);
            }
            self.push_newlines(1);
            self.push_indent(depth);
            self.out.push(close);
        }
    }

    /// One-item-per-line strategy for an anonymous option value list.
    ///
    /// Prints the opening bracket on the current line (after the option key),
    /// each child on its own indented line with its trailing line comment, and
    /// the closing bracket at `depth`. Leading/footer comments are preserved.
    /// This is a reusable layout strategy; named forms use
    /// [`Self::print_list_multiline`] instead.
    fn print_value_vertical(&mut self, node: &Node, children: &[Node], depth: usize) {
        let (open, close) = match &node.expr {
            Expr::List(kind, _) => ((*kind).open_char(), (*kind).close_char()),
            _ => ('(', ')'),
        };
        let inner = comments_strictly_inside(self.comments, node.span);

        self.out.push(open);

        if children.is_empty() {
            for c in inner.iter() {
                self.push_newlines(1);
                self.print_comment_line(c.id, depth + 1);
            }
            self.push_newlines(1);
            self.push_indent(depth);
            self.out.push(close);
            return;
        }

        // Comments are ordered by source position. Walk children and emit the
        // comments that fall before/between/after them, matching the flat
        // renderer's attachment but with line breaks instead of spaces.
        let mut ci = 0usize;
        for (i, child) in children.iter().enumerate() {
            let child_start = child.span.start.byte as usize;
            let child_end = child.span.end.byte as usize;

            // Comments before this child (leading for the first, or orphaned).
            let mut before = Vec::new();
            while ci < inner.len() && inner[ci].start < child_start {
                before.push(ci);
                ci += 1;
            }
            for idx in before {
                self.push_newlines(1);
                self.print_comment_line(inner[idx].id, depth + 1);
            }

            self.push_newlines(1);
            self.push_indent(depth + 1);
            self.print_attached(child, depth + 1);

            // Comments inside this child's span are printed by its own
            // renderer; skip past them. Comments in the gap after this child
            // (before the next child starts) are trailing line comments.
            while ci < inner.len() && inner[ci].start < child_end {
                ci += 1;
            }
            let next_start = children
                .get(i + 1)
                .map(|n| n.span.start.byte as usize)
                .unwrap_or(node.span.end.byte as usize);
            let mut trailing = Vec::new();
            while ci < inner.len() && inner[ci].start < next_start {
                trailing.push(ci);
                ci += 1;
            }
            for idx in trailing {
                if inner[idx].full_line {
                    self.push_newlines(1);
                    self.print_comment_line(inner[idx].id, depth + 1);
                } else {
                    self.print_comment_inline(inner[idx].id);
                }
            }
        }

        // Footer comments after the last child.
        while ci < inner.len() {
            let idx = ci;
            ci += 1;
            self.push_newlines(1);
            self.print_comment_line(inner[idx].id, depth + 1);
        }

        self.push_newlines(1);
        self.push_indent(depth);
        self.out.push(close);
    }

    /// Resolve the number of leading header tokens for a list.
    ///
    /// Order: consumer `header_range` hook (highest priority), per-head
    /// binding-atom table, then the generic heuristic (head plus one optional
    /// simple atom). Shared by the multiline and sorted-flat renderers so both
    /// agree on where options/rows begin.
    fn resolve_header_end(&self, node: &Node, children: &[Node], head: &str) -> usize {
        let mut header_end = default_header_end(children);
        if let Some(binding) = self.lang.header_binding_atoms(head) {
            let count = 1 + binding;
            let capped = count.min(children.len());
            // Never swallow a leading keyword option into the header.
            let mut end = 1usize;
            while end < capped && !is_keyword(&children[end]) {
                end += 1;
            }
            header_end = end;
        }
        let header_ctx = LayoutCtx {
            head,
            node,
            children,
            header_end,
            lang: self.lang,
            config: self.config,
        };
        if let Some(hooks) = self.lang.hooks
            && let Some(range) = hooks.header_range(&header_ctx)
        {
            header_end = range.token_count.clamp(1, children.len().max(1));
        }
        header_end
    }

    /// Render a non-write ordered form on a single line with its entries in
    /// configured [`OrderSpec`] order (A7). Returns `None` when `head` has no
    /// order spec, is a write form (write pairs keep source order, A6), or the
    /// rendered text does not fit the current line, in which case the caller
    /// falls through to the existing multiline path.
    ///
    /// Comments are attached to the reordered entries by source span and render
    /// inline, so reordering never detaches or drops them. Full-line comments
    /// cannot live on one line; their presence makes the caller use multiline
    /// via the earlier breaking-comment decision.
    fn render_flat_sorted(&mut self, node: &Node, children: &[Node]) -> Option<String> {
        let head = first_symbol(node).unwrap_or("");
        if self.lang.classes.is_write_form(head) {
            return None;
        }
        self.lang.ordering.order_for(head)?;

        let header_end = self.resolve_header_end(node, children, head);
        let inner = comments_strictly_inside(self.comments, node.span);

        // Mark comments strictly inside header children as printed with the
        // header. An inline comment in the gap between the header tokens and
        // the first entry is the header trailing comment; record it separately
        // and mark it used so entry attachment does not also claim it.
        let header_end_byte = children[header_end - 1].span.end.byte as usize;
        let header_next_start = children
            .get(header_end)
            .map(|n| n.span.start.byte as usize)
            .unwrap_or(node.span.end.byte as usize);
        let header_end_line = end_line_of(self.lines, children[header_end - 1].span);
        let mut used = vec![false; inner.len()];
        let mut header_gap_comment: Option<usize> = None;
        for child in &children[..header_end] {
            for (ci, c) in inner.iter().enumerate() {
                if c.start >= child.span.start.byte as usize
                    && c.start < child.span.end.byte as usize
                {
                    used[ci] = true;
                }
            }
        }
        for (ci, c) in inner.iter().enumerate() {
            if c.start >= header_end_byte
                && c.start < header_next_start
                && !c.full_line
                && c.start_line == header_end_line
            {
                used[ci] = true;
                header_gap_comment = Some(c.id);
                break;
            }
        }

        let entries = build_entries(self.lang, head, children, header_end);
        let entry_comments =
            attach_comments_to_entries(&entries, children, inner, &used, self.lines);

        let (open, close) = match &node.expr {
            Expr::List(kind, _) => ((*kind).open_char(), (*kind).close_char()),
            _ => ('(', ')'),
        };

        // Render into a scratch buffer. Width fit later accounts for the
        // current output column plus this text.
        let mut s = String::new();
        s.push(open);
        for (i, child) in children[..header_end].iter().enumerate() {
            if i > 0 {
                s.push(' ');
            }
            s.push_str(&self.render_flat(child));
        }
        if let Some(cid) = header_gap_comment {
            s.push(' ');
            s.push_str(self.comments[cid].rendered(self.config.trim_trailing_whitespace));
        }

        for (ei, entry) in entries.iter().enumerate() {
            // Leading comments render inline before the entry on the same line.
            for &cid in &entry_comments.leading[ei] {
                s.push(' ');
                s.push_str(self.comments[cid].rendered(self.config.trim_trailing_whitespace));
            }
            s.push(' ');
            self.render_entry_flat(entry, children, &mut s);
            if let Some(cid) = entry_comments.trailing[ei] {
                s.push(' ');
                s.push_str(self.comments[cid].rendered(self.config.trim_trailing_whitespace));
            }
        }
        for &cid in &entry_comments.footer {
            s.push(' ');
            s.push_str(self.comments[cid].rendered(self.config.trim_trailing_whitespace));
        }
        s.push(close);

        if self.fits_current_line(&s) {
            Some(s)
        } else {
            None
        }
    }

    /// Render one grouped entry onto a single line into `out`, using the flat
    /// source rendering of each participating child.
    fn render_entry_flat(&self, entry: &Entry, children: &[Node], out: &mut String) {
        match entry {
            Entry::Single(i) | Entry::Flag(i) => {
                out.push_str(&self.render_flat(&children[*i]));
            }
            Entry::KwVal { kw, val } => {
                out.push_str(&self.render_flat(&children[*kw]));
                out.push(' ');
                out.push_str(&self.render_flat(&children[*val]));
            }
            Entry::Tag { at, expr } => {
                out.push_str(&self.render_flat(&children[*at]));
                out.push(' ');
                out.push_str(&self.render_flat(&children[*expr]));
            }
            Entry::Variadic { kw, vals } => {
                out.push_str(&self.render_flat(&children[*kw]));
                for &i in vals {
                    out.push(' ');
                    out.push_str(&self.render_flat(&children[i]));
                }
            }
        }
    }

    fn print_list_multiline(&mut self, node: &Node, children: &[Node], depth: usize) {
        let body_depth = depth + 1;
        let (open, close) = match &node.expr {
            Expr::List(kind, _) => ((*kind).open_char(), (*kind).close_char()),
            _ => ('(', ')'),
        };
        let head = first_symbol(node).unwrap_or("");
        let inner = comments_strictly_inside(self.comments, node.span);

        if children.is_empty() {
            self.out.push(open);
            for c in inner {
                self.push_newlines(1);
                self.print_comment_line(c.id, body_depth);
            }
            self.push_newlines(1);
            self.push_indent(depth);
            self.out.push(close);
            return;
        }

        let header_end = self.resolve_header_end(node, children, head);

        let header_end_byte = children[header_end - 1].span.end.byte as usize;
        let header_end_line = end_line_of(self.lines, children[header_end - 1].span);
        let header_next_start = children
            .get(header_end)
            .map(|n| n.span.start.byte as usize)
            .unwrap_or(node.span.end.byte as usize);
        let mut used = vec![false; inner.len()];

        self.out.push(open);
        for (i, child) in children[..header_end].iter().enumerate() {
            if i > 0 {
                self.out.push(' ');
            }
            self.print_attached(child, body_depth);
        }

        // Inline comment in the gap between the header tokens and the first
        // option/body entry. A comment after an option is not a header comment;
        // it is attached to that entry below and moves with it on reorder.
        for (ci, c) in inner.iter().enumerate() {
            if c.start >= header_end_byte
                && c.start < header_next_start
                && !c.full_line
                && c.start_line == header_end_line
            {
                self.print_comment_inline(c.id);
                used[ci] = true;
                break;
            }
        }
        // Mark comments strictly inside header children as printed.
        for child in &children[..header_end] {
            for (ci, c) in inner.iter().enumerate() {
                if c.start >= child.span.start.byte as usize
                    && c.start < child.span.end.byte as usize
                {
                    used[ci] = true;
                }
            }
        }

        let entries = build_entries(self.lang, head, children, header_end);
        let entry_comments =
            attach_comments_to_entries(&entries, children, inner, &used, self.lines);

        for (ei, entry) in entries.iter().enumerate() {
            for &cid in &entry_comments.leading[ei] {
                self.push_newlines(1);
                self.print_comment_line(cid, body_depth);
            }
            self.push_newlines(1);
            self.push_indent(body_depth);
            self.print_entry(entry, children, body_depth);
            if let Some(cid) = entry_comments.trailing[ei] {
                self.print_comment_inline(cid);
            }
        }

        for &cid in &entry_comments.footer {
            self.push_newlines(1);
            self.print_comment_line(cid, body_depth);
        }

        self.push_newlines(1);
        self.push_indent(depth);
        self.out.push(close);
    }

    fn print_entry(&mut self, entry: &Entry, children: &[Node], depth: usize) {
        match entry {
            Entry::Single(i) | Entry::Flag(i) => {
                self.print_attached(&children[*i], depth);
            }
            Entry::KwVal { kw, val } => {
                self.out.push_str(slice(self.source, children[*kw].span));
                self.out.push(' ');
                self.print_attached(&children[*val], depth);
            }
            Entry::Tag { at, expr } => {
                self.out.push_str(slice(self.source, children[*at].span));
                self.out.push(' ');
                self.print_attached(&children[*expr], depth);
            }
            Entry::Variadic { kw, vals } => {
                self.out.push_str(slice(self.source, children[*kw].span));
                if vals.is_empty() {
                    return;
                }
                let has_multi = vals.iter().any(|&i| self.must_be_multiline(&children[i]));
                let flat_len: usize = vals
                    .iter()
                    .map(|&i| 1 + self.render_flat(&children[i]).chars().count())
                    .sum();
                if !has_multi
                    && (self.config.max_width == 0
                        || self.current_col() + flat_len <= self.config.max_width)
                {
                    for &i in vals {
                        self.out.push(' ');
                        self.out.push_str(&self.render_flat(&children[i]));
                    }
                } else {
                    for &i in vals {
                        self.push_newlines(1);
                        self.print_node(&children[i], depth + 1);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Comment attachment to (possibly reordered) entries
// ---------------------------------------------------------------------------

struct EntryComments {
    leading: Vec<Vec<usize>>,
    trailing: Vec<Option<usize>>,
    footer: Vec<usize>,
}

/// Attach inner comments to entries. Entries may be in configured print order
/// (reordered), so comments are matched by source position: `order` maps print
/// entry indices sorted by their original start byte, and leading/trailing
/// buckets are indexed by print entry index. This is what lets a comment move
/// with its option instead of blocking the reorder.
fn attach_comments_to_entries(
    entries: &[Entry],
    children: &[Node],
    inner: &[CommentInfo],
    used: &[bool],
    lines: &LineIndex,
) -> EntryComments {
    let mut leading = vec![Vec::new(); entries.len()];
    let mut trailing = vec![None; entries.len()];
    let mut footer = Vec::new();

    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&ei| children[entries[ei].first_idx()].span.start.byte);

    for (ci, c) in inner.iter().enumerate() {
        if used[ci] {
            continue;
        }

        // Skip comments strictly inside an entry's child node span.
        let inside_child = order.iter().any(|&ei| {
            let e = &entries[ei];
            (e.first_idx()..=e.last_idx()).any(|idx| {
                let s = children[idx].span;
                c.start >= s.start.byte as usize && c.start < s.end.byte as usize
            })
        });
        if inside_child {
            continue;
        }

        // Inline trailing comment on the same line as the preceding entry.
        if !c.full_line
            && let Some(&prev_ei) = order.iter().rev().find(|&&ei| {
                let last = &children[entries[ei].last_idx()];
                last.span.end.byte as usize <= c.start
                    && end_line_of(lines, last.span) == c.start_line
            })
            && trailing[prev_ei].is_none()
        {
            trailing[prev_ei] = Some(c.id);
            continue;
        }

        // Otherwise attach to the next entry in source order, or to footer.
        if let Some(&next_ei) = order
            .iter()
            .find(|&&ei| children[entries[ei].first_idx()].span.start.byte as usize > c.start)
        {
            leading[next_ei].push(c.id);
        } else {
            footer.push(c.id);
        }
    }

    EntryComments {
        leading,
        trailing,
        footer,
    }
}

fn footer_will_move_trailing(attached: &EntryComments, ui: usize) -> bool {
    attached.trailing.get(ui).copied().flatten().is_some()
}
