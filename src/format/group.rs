//! Entry grouping, comment re-attachment and the width-aware list printer.
//!
//! Generic half of the formatter, ported from the `kozo-lang` formatter group
//! (`format_group.rs`, migrated from `kozo-ide`). All language-specific names
//! arrive through [`LangTables`]; this module carries no head or keyword
//! vocabulary of its own.

use super::*;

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
        if let Some(hooks) = self.lang.hooks {
            match hooks.break_decision(&ctx) {
                BreakRule::ForceMultiLine => return true,
                BreakRule::ForceFlat => return false,
                BreakRule::Auto => {}
            }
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

        let head = ctx.head;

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
                let force_multi = self.must_be_multiline(node);
                if !force_multi {
                    let flat = self.render_flat(node);
                    if self.fits_current_line(&flat) {
                        self.out.push_str(&flat);
                        return;
                    }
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

        // Header extent resolution order:
        //   1. consumer header_range hook (highest priority),
        //   2. per-head binding-atom table,
        //   3. generic heuristic (head plus one optional simple atom).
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
