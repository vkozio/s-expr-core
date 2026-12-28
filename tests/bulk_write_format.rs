//! Neutral engine tests for bulk write layout, flat option sorting,
//! unbreakable clean write data and author-break preservation.
//!
//! These fixtures use generic fake head/option names only; the formatter core
//! carries no consumer vocabulary. Every fixture is formatted twice and the
//! second pass must be byte-identical (idempotency).

use s_expr_core::{
    Classes, DialectConfig, FormatConfig, LangTables, MissingOrder, MissingPlacement, OrderSpec,
    OrderingRules, format_lossless_with,
};

fn square_dialect() -> DialectConfig {
    DialectConfig {
        enable_square_brackets: true,
        ..DialectConfig::default()
    }
}

fn config(width: usize) -> FormatConfig {
    FormatConfig {
        max_width: width,
        ..FormatConfig::default()
    }
}

fn format(src: &str, dialect: &DialectConfig, width: usize, tables: &LangTables) -> String {
    format_lossless_with(src, dialect, &config(width), tables).expect("lossless format")
}

/// Format once, then again; assert the second pass is byte-identical. Returns
/// the first-pass output.
fn assert_idempotent(
    src: &str,
    dialect: &DialectConfig,
    width: usize,
    tables: &LangTables,
) -> String {
    let once = format(src, dialect, width, tables);
    let twice = format(&once, dialect, width, tables);
    assert_eq!(
        once, twice,
        "second format pass not idempotent:\n--- once ---\n{once}\n--- twice ---\n{twice}"
    );
    once
}

/// Write head `insert` with no ordering: write pairs keep source order (A6),
/// and clean write data never breaks by width or option count (A4).
fn write_tables() -> LangTables {
    LangTables {
        classes: Classes {
            write_forms: &["insert"],
            ..Classes::default()
        },
        ..LangTables::default()
    }
}

/// Ordered declarative head `relation` with a flag and a canonical option
/// order `columns, key, stored` (A7).
fn relation_order_tables() -> LangTables {
    static ORD: &[(&str, OrderSpec)] = &[(
        "relation",
        OrderSpec {
            known: &["columns", "key", "stored"],
            placement: MissingPlacement::Tail,
            missing_order: MissingOrder::Source,
        },
    )];
    LangTables {
        classes: Classes {
            flags: &["stored"],
            ..Classes::default()
        },
        ordering: OrderingRules {
            orders: ORD,
            ..OrderingRules::default()
        },
        ..LangTables::default()
    }
}

/// Write head that also carries an order spec. OrderSpec must NOT reorder
/// write pairs (A6); the spec is ignored for write heads in the flat path.
fn ordered_write_tables() -> LangTables {
    static ORD: &[(&str, OrderSpec)] = &[(
        "insert",
        OrderSpec {
            known: &["id", "name"],
            placement: MissingPlacement::Tail,
            missing_order: MissingOrder::Source,
        },
    )];
    LangTables {
        classes: Classes {
            write_forms: &["insert"],
            ..Classes::default()
        },
        ordering: OrderingRules {
            orders: ORD,
            ..OrderingRules::default()
        },
        ..LangTables::default()
    }
}
fn threshold_tables() -> LangTables {
    static ORD: &[(&str, OrderSpec)] = &[(
        "decl",
        OrderSpec {
            known: &["alpha", "beta", "gamma"],
            placement: MissingPlacement::Tail,
            missing_order: MissingOrder::Source,
        },
    )];
    LangTables {
        ordering: OrderingRules {
            orders: ORD,
            ..OrderingRules::default()
        },
        break_if_keyword_options_at_least: &[("decl", 3)],
        ..LangTables::default()
    }
}

// ---- step 2 / A7: flat forms sort options -------------------------------

#[test]
fn flat_relation_sorts_options_in_canonical_order() {
    let src = "(relation foo :stored :key (a) :columns ((a string) (b int)))\n";
    let out = assert_idempotent(
        src,
        &DialectConfig::default(),
        200,
        &relation_order_tables(),
    );
    let columns = out.find(":columns").expect("columns present");
    let key = out.find(":key").expect("key present");
    let stored = out.find(":stored").expect("stored present");
    assert!(
        columns < key && key < stored,
        "flat form should sort columns, key, stored: {out}"
    );
    // Short form stays on one line (only the trailing final newline).
    assert!(
        !out.trim_end_matches('\n').contains('\n'),
        "ordered short form should stay flat: {out}"
    );
}

#[test]
fn threshold_hit_short_form_stays_flat_when_it_fits() {
    // Owner ruling: a short form never breaks by option count alone. Three
    // options meet the threshold, the flat text (53 chars) fits width 80, so
    // the form stays on one line and options sort canonically.
    let src = "(decl x :gamma 3 :alpha ((a string) (b int)) :beta 2)\n";
    let out = assert_idempotent(src, &DialectConfig::default(), 80, &threshold_tables());
    assert!(
        !out.trim_end_matches('\n').contains('\n'),
        "short threshold form must stay flat at width 80: {out}"
    );
    let alpha = out.find(":alpha").expect("alpha present");
    let beta = out.find(":beta").expect("beta present");
    let gamma = out.find(":gamma").expect("gamma present");
    assert!(alpha < beta && beta < gamma, "options sorted: {out}");
}

#[test]
fn threshold_hit_long_form_breaks_when_flat_overflows() {
    // Same form, width 30: the flat text overflows, so the threshold applies
    // and the form lays out multiline with options still canonical.
    let src = "(decl x :gamma 3 :alpha ((a string) (b int)) :beta 2)\n";
    let out = assert_idempotent(src, &DialectConfig::default(), 30, &threshold_tables());
    assert!(
        out.trim_end_matches('\n').contains('\n'),
        "overflowing threshold form must break: {out}"
    );
    let alpha = out.find(":alpha").expect("alpha present");
    let beta = out.find(":beta").expect("beta present");
    let gamma = out.find(":gamma").expect("gamma present");
    assert!(
        alpha < beta && beta < gamma,
        "options sorted in multiline: {out}"
    );
}

#[test]
fn write_pairs_are_not_sorted_even_with_order_spec() {
    // A6: OrderSpec applies to declarative option sets, never write pairs.
    let src = "(insert foo :name \"n\" :id 1)\n";
    let out = assert_idempotent(src, &DialectConfig::default(), 200, &ordered_write_tables());
    let name = out.find(":name").expect("name present");
    let id = out.find(":id").expect("id present");
    assert!(name < id, "write pairs must keep source order: {out}");
}

// ---- step 3 / A4: long clean write data never wraps ----------------------

#[test]
fn long_clean_write_stays_flat_regardless_of_width() {
    let src = "(insert items :id 1 :ref \"urn:kozo:example:item:0001\" :name \"A very long descriptive item name for the catalogue\" :price 1999 :stock 42 :active true :note \"restock weekly\")\n";
    let out = assert_idempotent(src, &DialectConfig::default(), 80, &write_tables());
    assert!(
        !out.trim_end_matches('\n').contains('\n'),
        "clean write data must not wrap by width: {out}"
    );
    // Every pair survives on the single line.
    for needle in [
        ":id 1",
        ":ref",
        ":name",
        ":price 1999",
        ":stock 42",
        ":active true",
        ":note",
    ] {
        assert!(out.contains(needle), "missing {needle} in: {out}");
    }
}

// ---- step 4: comments in write data --------------------------------------

#[test]
fn write_with_inline_comment_between_pairs_goes_multiline_and_is_stable() {
    // A `;` line comment followed by more pairs cannot stay on one flat line
    // (it would comment out the following tokens). The multiline entry path
    // attaches it to its entry and stays idempotent.
    let src = "(insert items :id 1 ; ident\n :name \"x\")\n";
    let out = assert_idempotent(src, &DialectConfig::default(), 200, &write_tables());
    assert!(out.contains("; ident"), "comment preserved: {out}");
    assert!(out.contains(":id 1"), "id pair preserved: {out}");
    assert!(out.contains(":name \"x\""), "name pair preserved: {out}");
    // The comment stays on the :id line, and :name is on its own line.
    let id_line = out.lines().find(|l| l.contains(":id 1")).unwrap_or("");
    assert!(
        id_line.contains("; ident"),
        "comment should follow :id entry: {id_line}\n{out}"
    );
}

#[test]
fn write_with_full_line_comment_goes_multiline() {
    // A full-line comment between pairs is a physical line break; the form
    // takes the multiline entry path (current behavior), noted as the
    // documented exception to flat write data.
    let src = "(insert items :id 1\n;; full line\n :name \"x\")\n";
    let out = assert_idempotent(src, &DialectConfig::default(), 200, &write_tables());
    assert!(
        out.contains(";; full line"),
        "full-line comment preserved: {out}"
    );
    assert!(out.contains(":id 1"), "id preserved: {out}");
    assert!(out.contains(":name \"x\""), "name preserved: {out}");
    assert!(out.lines().count() > 1, "expected multiline output: {out}");
}

#[test]
fn long_trailing_comment_after_form_does_not_break() {
    // A5: comment text length never triggers a break. The trailing comment is
    // outside the node span and stays on the form's line.
    let src = "(a 1) ; this is a very long trailing comment that definitely exceeds the width limit of eighty columns easily\n";
    let out = assert_idempotent(src, &DialectConfig::default(), 40, &LangTables::default());
    assert!(
        !out.trim_end_matches('\n').contains('\n'),
        "long trailing comment must not force a break: {out}"
    );
    assert!(out.contains("; this is a very long trailing comment"));
}

// ---- step 5 / A2, A3: bulk tuple rows ------------------------------------

#[test]
fn bulk_zero_rows_is_named_pairs_path() {
    // No square children: ordinary write form, stays flat.
    let src = "(insert t :id 1 :name \"x\")\n";
    let out = assert_idempotent(src, &square_dialect(), 200, &write_tables());
    assert!(
        !out.trim_end_matches('\n').contains('\n'),
        "expected flat: {out}"
    );
}

#[test]
fn bulk_one_row_stays_flat() {
    let src = "(insert t [1 2])\n";
    let out = assert_idempotent(src, &square_dialect(), 200, &write_tables());
    assert_eq!(
        out.trim_end(),
        "(insert t [1 2])",
        "single row stays flat: {out}"
    );
}

#[test]
fn bulk_three_rows_print_one_per_line() {
    let src = "(insert t [1 2] [3 4] [5 6])\n";
    let out = assert_idempotent(src, &square_dialect(), 200, &write_tables());
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines.len() >= 4,
        "expected header + 3 rows (close rides last row), got:\n{out}"
    );
    assert!(lines[0].contains("(insert t"), "header line: {out}");
    assert!(out.contains("[1 2]"), "row 1: {out}");
    assert!(out.contains("[3 4]"), "row 2: {out}");
    assert!(out.contains("[5 6]"), "row 3: {out}");
    // Each row on its own line.
    for row in ["[1 2]", "[3 4]", "[5 6]"] {
        let count = out.lines().filter(|l| l.contains(row)).count();
        assert_eq!(
            count, 1,
            "row {row} should appear on exactly one line: {out}"
        );
    }
}

#[test]
fn bulk_long_row_is_never_wrapped() {
    // A4: a row is rendered flat however long; width does not wrap row internals.
    let src =
        "(insert some_long_relation_name [1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20])\n";
    let out = assert_idempotent(src, &square_dialect(), 40, &write_tables());
    let row_line = out
        .lines()
        .find(|l| l.contains("[1 2 3"))
        .unwrap_or_else(|| panic!("row line missing in: {out}"));
    assert!(
        row_line.contains("19 20]"),
        "the whole row must stay on one line, never wrapped: {row_line}\nfull:\n{out}"
    );
}

#[test]
fn bulk_mixed_rows_and_named_pairs_are_lossless() {
    // Invalid parser shape (rows mixed with named pairs), but the formatter is
    // lossless: nothing is dropped or reordered. Rows and the interspersed pair
    // all appear, in source order.
    let src = "(insert t [1 2] :id 9 [3 4])\n";
    let out = assert_idempotent(src, &square_dialect(), 200, &write_tables());
    let r1 = out.find("[1 2]").expect("row 1");
    let id = out.find(":id 9").expect("named pair");
    let r2 = out.find("[3 4]").expect("row 2");
    assert!(
        r1 < id && id < r2,
        "source order preserved (row, pair, row): {out}"
    );
}

#[test]
fn square_list_outside_write_head_keeps_generic_rules() {
    // Recognition must not fire for plain value lists: a square list as an
    // option value keeps generic list layout and stays one line when it fits.
    let src = "(select :v [1 2 3])\n";
    let out = assert_idempotent(src, &square_dialect(), 200, &LangTables::default());
    assert_eq!(
        out.trim_end(),
        "(select :v [1 2 3])",
        "plain square value: {out}"
    );
}

// ---- step 6 / A8: author breaks between options are preserved -------------

#[test]
fn author_broken_ordered_relation_stays_multiline_and_sorted() {
    let src = "(relation foo\n :stored\n :key (a))\n";
    let out = assert_idempotent(
        src,
        &DialectConfig::default(),
        200,
        &relation_order_tables(),
    );
    assert!(
        out.lines().count() > 1,
        "author multiline layout preserved: {out}"
    );
    // Sorted: key before stored.
    let key = out.find(":key").expect("key");
    let stored = out.find(":stored").expect("stored");
    assert!(
        key < stored,
        "options still sorted in multiline output: {out}"
    );
}

#[test]
fn author_break_in_clean_write_data_is_collapsed() {
    // Write data is exempt from A8: the author's line breaks between write pairs
    // do not force multiline; clean write data renders flat (A4).
    let src = "(insert items\n :id 1\n :name \"x\")\n";
    let out = assert_idempotent(src, &DialectConfig::default(), 200, &write_tables());
    assert!(
        !out.trim_end_matches('\n').contains('\n'),
        "write pairs should collapse to flat: {out}"
    );
    assert!(
        out.contains(":id 1") && out.contains(":name \"x\""),
        "pairs preserved: {out}"
    );
}

// ---- regression: comments inside bulk forms must not be lost -------------
// v0.9.0 printed bulk rows through a path that never emitted comments
// strictly inside the form; these fixtures pin lossless attachment.

#[test]
fn bulk_trailing_comment_after_row_stays_on_row_line() {
    let src = "(insert t [1 2] ; first row\n [3 4])\n";
    let out = assert_idempotent(src, &square_dialect(), 200, &write_tables());
    assert!(out.contains("; first row"), "comment must survive: {out}");
    let row_line = out
        .lines()
        .find(|l| l.contains("[1 2]"))
        .expect("row 1 line");
    assert!(
        row_line.contains("; first row"),
        "comment stays on its row line: {out}"
    );
    assert!(out.contains("[3 4]"), "row 2 preserved: {out}");
}

#[test]
fn bulk_standalone_comment_before_row_prints_on_own_line() {
    let src = "(insert t ;; about rows\n [1 2] [3 4])\n";
    let out = assert_idempotent(src, &square_dialect(), 200, &write_tables());
    assert!(out.contains(";; about rows"), "comment must survive: {out}");
    let comment_line = out
        .lines()
        .find(|l| l.contains(";; about rows"))
        .expect("comment line");
    assert!(
        !comment_line.contains("[1 2]"),
        "standalone comment gets its own line: {out}"
    );
}

#[test]
fn bulk_trailing_comment_before_close_survives_as_footer() {
    let src = "(insert t [1 2] [3 4] ; done\n)\n";
    let out = assert_idempotent(src, &square_dialect(), 200, &write_tables());
    assert!(
        out.contains("; done"),
        "trailing comment must survive: {out}"
    );
    assert!(
        out.contains("[1 2]") && out.contains("[3 4]"),
        "rows preserved: {out}"
    );
}

#[test]
fn bulk_comment_inside_row_is_preserved_by_row_rendering() {
    let src = "(insert t [1 ; why\n 2] [3 4])\n";
    let out = assert_idempotent(src, &square_dialect(), 200, &write_tables());
    assert!(out.contains("; why"), "inner comment must survive: {out}");
    assert!(out.contains("[3 4]"), "other row preserved: {out}");
}

// ---- regression: square values in write pairs are not bulk rows ----------
// v0.9.0 counted every square child after the header as a row, so
// `(insert t :v [1 2] :w [3 4])` was misread as a 2-row bulk form. The scan
// now consumes a non-flag keyword's value child before it looks for rows.

#[test]
fn square_values_in_named_pairs_are_not_bulk_rows() {
    let src = "(insert t :v [1 2] :w [3 4])\n";
    let out = assert_idempotent(src, &square_dialect(), 200, &write_tables());
    assert_eq!(
        out.trim_end(),
        "(insert t :v [1 2] :w [3 4])",
        "named pairs with square values stay flat and unsplit: {out}"
    );
}

#[test]
fn one_square_value_after_named_pairs_does_not_trigger_bulk() {
    let src = "(insert t :id 1 :v [9 9])\n";
    let out = assert_idempotent(src, &square_dialect(), 200, &write_tables());
    assert_eq!(
        out.trim_end(),
        "(insert t :id 1 :v [9 9])",
        "single named form: {out}"
    );
}

#[test]
fn bulk_rows_with_named_tail_stay_rows_with_tail_after() {
    // Real rows plus a `:require` tail: rows print per line, tail follows in
    // source position. This distinguishes rows from square pair values.
    let src = "(insert t [1 2] [3 4] :require r)\n";
    let out = assert_idempotent(src, &square_dialect(), 200, &write_tables());
    let r1 = out.find("[1 2]").expect("row 1");
    let r2 = out.find("[3 4]").expect("row 2");
    let req = out.find(":require r").expect("require tail");
    assert!(r1 < r2 && r2 < req, "rows then tail in source order: {out}");
    let row1_line = out
        .lines()
        .find(|l| l.contains("[1 2]"))
        .expect("row1 line");
    assert!(
        !row1_line.contains("[3 4]"),
        "rows on separate lines: {out}"
    );
}
