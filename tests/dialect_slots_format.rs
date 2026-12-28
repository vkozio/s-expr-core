//! Acceptance tests for the 0.6.0 dialect/slots/cursor/diagnostic/format wave.
//!
//! Every mode is default-off; the default dialect corpus stays byte-identical.

use s_expr_core::{
    AtomKind, Classes, DialectConfig, Expr, FormatConfig, LangTables, LineEnding, Node,
    OrderingRules, ParseErrorCode, Slots, atom_at, format_lossless, format_lossless_with,
    in_string_at, parse, parse_recovering, parse_with_dialect, pretty_print,
};

fn dialect_with(f: impl FnOnce(&mut DialectConfig)) -> DialectConfig {
    let mut d = DialectConfig::default();
    f(&mut d);
    d
}

fn only_atom(src: &str, d: &DialectConfig) -> AtomKind {
    let nodes = parse_with_dialect(src, d).expect("parse ok");
    assert_eq!(nodes.len(), 1, "single top-level form for {src:?}");
    match &nodes[0].expr {
        Expr::Atom(a) => a.clone(),
        other => panic!("expected atom, got {other:?}"),
    }
}

// ---- step 1: dialect atom modes, default-off -----------------------------

#[test]
fn default_dialect_keeps_new_atoms_as_symbols() {
    let d = DialectConfig::default();
    assert!(!d.uint_suffix);
    assert!(!d.radix_integers);
    assert!(!d.float_words);
    assert_eq!(d.parameter_prefix, None);
    assert!(d.value_words.is_empty());

    assert_eq!(only_atom("42u", &d), AtomKind::Symbol("42u".into()));
    assert_eq!(only_atom("0xff", &d), AtomKind::Symbol("0xff".into()));
    assert_eq!(only_atom("nan", &d), AtomKind::Symbol("nan".into()));
    assert_eq!(only_atom("$foo", &d), AtomKind::Symbol("$foo".into()));
    assert_eq!(only_atom("null", &d), AtomKind::Symbol("null".into()));
}

#[test]
fn unsigned_suffix_mode_on() {
    let d = dialect_with(|c| c.uint_suffix = true);
    assert_eq!(only_atom("42u", &d), AtomKind::Unsigned(42));
    // overflow falls through to symbol, never a lexer error
    let big = format!("{}u", u64::MAX as u128 + 1);
    assert_eq!(only_atom(&big, &d), AtomKind::Symbol(big.clone()));
    // signed text is not unsigned
    assert_eq!(only_atom("-42u", &d), AtomKind::Symbol("-42u".into()));
    // suffix mode off: plain symbol
    let off = DialectConfig::default();
    assert_eq!(only_atom("42u", &off), AtomKind::Symbol("42u".into()));
}

#[test]
fn radix_integers_mode_on() {
    let d = dialect_with(|c| c.radix_integers = true);
    assert_eq!(only_atom("0xff", &d), AtomKind::Integer(255));
    assert_eq!(only_atom("0b101", &d), AtomKind::Integer(5));
    assert_eq!(only_atom("-0x10", &d), AtomKind::Integer(-16));
    // negative magnitude 2^63 -> i64::MIN special case
    assert_eq!(
        only_atom("-0x8000000000000000", &d),
        AtomKind::Integer(i64::MIN)
    );
    // positive overflow beyond i64 falls through to symbol
    let over = "0x10000000000000000";
    assert_eq!(only_atom(over, &d), AtomKind::Symbol(over.into()));
    // malformed radix text is not classified as radix
    assert_eq!(only_atom("0x", &d), AtomKind::Symbol("0x".into()));
}

#[test]
fn float_words_mode_on() {
    let d = dialect_with(|c| c.float_words = true);
    for (src, check) in [
        ("nan", f64::is_nan as fn(f64) -> bool),
        ("inf", |v| v == f64::INFINITY),
        ("-inf", |v| v == f64::NEG_INFINITY),
    ] {
        match only_atom(src, &d) {
            AtomKind::Float(v) => assert!(check(v), "word {src} gave {v}"),
            other => panic!("expected float for {src}, got {other:?}"),
        }
    }
    // off by default
    let off = DialectConfig::default();
    assert!(matches!(only_atom("nan", &off), AtomKind::Symbol(_)));
}

#[test]
fn parameter_prefix_custom_and_default_off() {
    let custom = dialect_with(|c| c.parameter_prefix = Some('?'));
    match only_atom("?name", &custom) {
        AtomKind::Parameter(text) => assert_eq!(text, "?name"),
        other => panic!("expected parameter, got {other:?}"),
    }
    // prefix alone with no name is a symbol
    assert_eq!(only_atom("?", &custom), AtomKind::Symbol("?".into()));
    // default '$' is NOT a prefix unless configured
    let off = DialectConfig::default();
    assert_eq!(only_atom("$foo", &off), AtomKind::Symbol("$foo".into()));
    let dollar = dialect_with(|c| c.parameter_prefix = Some('$'));
    assert!(matches!(
        only_atom("$foo", &dollar),
        AtomKind::Parameter(t) if t == "$foo"
    ));
}

#[test]
fn value_words_configured_and_unconfigured() {
    let d = dialect_with(|c| c.value_words = &["null", "none"]);
    assert_eq!(only_atom("null", &d), AtomKind::Word("null".into()));
    assert_eq!(only_atom("none", &d), AtomKind::Word("none".into()));
    // not in table -> ordinary classification (symbol here)
    assert_eq!(only_atom("other", &d), AtomKind::Symbol("other".into()));
    // empty table default
    let off = DialectConfig::default();
    assert_eq!(only_atom("null", &off), AtomKind::Symbol("null".into()));
}

#[test]
fn classification_order_unsigned_before_radix_before_words() {
    // A value word that also looks like nothing else still wins only after
    // earlier stages; unsigned wins over integer for `Nu` suffix text.
    let d = dialect_with(|c| {
        c.uint_suffix = true;
        c.value_words = &["42u"];
    });
    // unsigned is classified before value words.
    assert_eq!(only_atom("42u", &d), AtomKind::Unsigned(42));
}

// ---- shared classifier: recover == strict --------------------------------

#[test]
fn recover_and_strict_classify_new_kinds_identically() {
    let d = dialect_with(|c| {
        c.uint_suffix = true;
        c.radix_integers = true;
        c.float_words = true;
        c.parameter_prefix = Some('$');
        c.value_words = &["null"];
    });
    let src = "(42u 0xff nan $p null -3 1.5)";
    let strict = parse_with_dialect(src, &d).expect("strict parse");
    let rec = parse_recovering(src, &d);
    assert!(rec.errors.is_empty(), "unexpected recover errors");

    fn kinds(nodes: &[Node]) -> Vec<AtomKind> {
        let mut out = Vec::new();
        fn walk(nodes: &[Node], out: &mut Vec<AtomKind>) {
            for n in nodes {
                match &n.expr {
                    Expr::Atom(a) => out.push(a.clone()),
                    Expr::List(_, ch) => walk(ch, out),
                    Expr::Error(_) => {}
                }
            }
        }
        walk(nodes, &mut out);
        out
    }
    assert_eq!(kinds(&strict).len(), kinds(&rec.nodes).len());
    let ks = kinds(&strict);
    let kr = kinds(&rec.nodes);
    let expected = [
        AtomKind::Unsigned(42),
        AtomKind::Integer(255),
        AtomKind::Float(f64::NAN),
        AtomKind::Parameter("$p".into()),
        AtomKind::Word("null".into()),
        AtomKind::Integer(-3),
        AtomKind::Float(1.5),
    ];
    assert_eq!(ks.len(), expected.len());
    for (a, b) in ks.iter().zip(kr.iter()) {
        match (a, b) {
            (AtomKind::Float(x), AtomKind::Float(y)) => {
                assert!(x.is_nan() && y.is_nan() || x == y, "{x} vs {y}");
            }
            _ => assert_eq!(a, b),
        }
    }
    for (got, want) in ks.iter().zip(expected.iter()) {
        match (got, want) {
            (AtomKind::Float(x), AtomKind::Float(y)) => {
                assert!(x.is_nan() && y.is_nan() || x == y);
            }
            _ => assert_eq!(got, want),
        }
    }
}

// ---- pretty round-trip per new kind --------------------------------------

#[test]
fn new_kinds_pretty_round_trip() {
    let d = dialect_with(|c| {
        c.uint_suffix = true;
        c.radix_integers = true;
        c.float_words = true;
        c.parameter_prefix = Some('$');
        c.value_words = &["null"];
    });
    let src = "(42u 255 nan $p null)";
    let first = parse_with_dialect(src, &d).expect("parse");
    let printed = pretty_print(&first);
    // canonical spellings
    assert!(printed.contains("42u"), "unsigned spelling: {printed}");
    assert!(printed.contains("nan"), "float word spelling: {printed}");
    assert!(printed.contains("$p"), "parameter full text: {printed}");
    assert!(printed.contains("null"), "word spelling: {printed}");

    let second = parse_with_dialect(&printed, &d).expect("reparse");
    let a = first[0].as_list().unwrap();
    let b = second[0].as_list().unwrap();
    let ka: Vec<AtomKind> = a
        .iter()
        .map(|n| match &n.expr {
            Expr::Atom(x) => x.clone(),
            _ => panic!(),
        })
        .collect();
    let kb: Vec<AtomKind> = b
        .iter()
        .map(|n| match &n.expr {
            Expr::Atom(x) => x.clone(),
            _ => panic!(),
        })
        .collect();
    // NaN != NaN, compare via JSON-free structural check on the non-nan kinds.
    assert_eq!(ka.len(), kb.len());
    for (x, y) in ka.iter().zip(kb.iter()) {
        match (x, y) {
            (AtomKind::Float(fx), AtomKind::Float(fy)) => {
                assert!(fx.is_nan() && fy.is_nan() || fx == fy);
            }
            _ => assert_eq!(x, y),
        }
    }
}

// ---- Slots primitive ------------------------------------------------------

fn list_children(src: &str) -> Vec<Node> {
    let nodes = parse(src).expect("parse");
    match &nodes[0].expr {
        Expr::List(_, ch) => ch.clone(),
        _ => panic!("expected list"),
    }
}

#[test]
fn slots_positional_named_has_and_suffix() {
    let children = list_children("(m :a 1 :b 2 :flag)");
    // Build a parent list node to view with Slots::of.
    let parent = Node::list(children.clone(), Default::default());
    let slots = Slots::of(&parent).expect("slots of list");
    assert_eq!(slots.len(), 6);
    assert!(slots.has("a"));
    assert!(slots.has("b"));
    assert!(!slots.has("missing"));
    assert_eq!(slots.positional(0).and_then(|n| n.as_symbol()), Some("m"));
    assert_eq!(slots.named("a").and_then(|n| n.as_integer()), Some(1));
    assert_eq!(slots.named("b").and_then(|n| n.as_integer()), Some(2));

    // suffix scan: option run starts after the head symbol `m` (index 1).
    let tail = Slots::suffix(&parent, 1).expect("suffix");
    let opts = tail.options(&["a", "b"], &["flag"]).expect("options");
    let names: Vec<&str> = opts.iter().map(|(k, _)| *k).collect();
    assert_eq!(names, vec!["a", "b", "flag"]);
}

#[test]
fn slots_unknown_option_error_has_keyword_span() {
    // Option scan runs on the suffix after the head symbol.
    let children = list_children("(m :nope 1)");
    let parent = Node::list(children, Default::default());
    let tail = Slots::suffix(&parent, 1).unwrap();
    let err = tail.options(&["a"], &[]).expect_err("unknown option");
    assert_eq!(err.code, ParseErrorCode::UnknownOption);
    let list = parent.as_list().unwrap();
    assert_eq!(list[1].as_keyword(), Some("nope"));
    // error span is exactly the `:nope` keyword node.
    assert_eq!(err.span, list[1].span);
}

#[test]
fn slots_duplicate_option_error_second_span() {
    let children = list_children("(m :a 1 :a 2)");
    let parent = Node::list(children, Default::default());
    let tail = Slots::suffix(&parent, 1).unwrap();
    let err = tail.options(&["a"], &[]).expect_err("duplicate");
    assert_eq!(err.code, ParseErrorCode::DuplicateOption);
    // second `:a` keyword is list child index 3 (m, :a, 1, :a, 2).
    let list = parent.as_list().unwrap();
    assert_eq!(list[3].as_keyword(), Some("a"));
    assert_eq!(err.span, list[3].span);
}

#[test]
fn slots_duplicate_flag_is_error() {
    let children = list_children("(m :f :f)");
    let parent = Node::list(children, Default::default());
    let tail = Slots::suffix(&parent, 1).unwrap();
    let err = tail.options(&[], &["f"]).expect_err("dup flag");
    assert_eq!(err.code, ParseErrorCode::DuplicateOption);
}

#[test]
fn slots_missing_option_value_error() {
    // `:a` is a value option (in allowed, not flags) with no following node.
    let children = list_children("(m :a)");
    let parent = Node::list(children, Default::default());
    let tail = Slots::suffix(&parent, 1).unwrap();
    let err = tail.options(&["a"], &[]).expect_err("missing value");
    assert_eq!(err.code, ParseErrorCode::MissingOptionValue);
}

#[test]
fn slots_odd_arguments_error_on_non_keyword() {
    // A suffix that starts at a value position (not a keyword) is odd arguments.
    let children = list_children("(m 42 :a 1)");
    let parent = Node::list(children, Default::default());
    // suffix from index 1 begins with the integer 42, not a keyword.
    let tail = Slots::suffix(&parent, 1).unwrap();
    let err = tail.options(&["a"], &[]).expect_err("odd arguments");
    assert_eq!(err.code, ParseErrorCode::OddArguments);
}

#[test]
fn slots_flag_entry_value_is_keyword_node() {
    let children = list_children("(m :v :a 1)");
    let parent = Node::list(children, Default::default());
    let tail = Slots::suffix(&parent, 1).unwrap();
    let opts = tail.options(&["a"], &["v"]).expect("options");
    // flag entry value is the keyword node itself.
    let (k, node) = &opts[0];
    assert_eq!(*k, "v");
    assert_eq!(node.as_keyword(), Some("v"));
}

// ---- decision 3: fallible accessors --------------------------------------

#[test]
fn expect_accessors_return_span_errors() {
    let nodes = parse("(foo 5)").expect("parse");
    let children = nodes[0].as_list().unwrap();
    assert_eq!(children[0].expect_symbol().unwrap(), "foo");
    assert!(children[1].expect_symbol().is_err());
    let e = children[1].expect_string().unwrap_err();
    assert_eq!(e.code, ParseErrorCode::InvalidAtom);
    assert_eq!(e.span, children[1].span);
    assert_eq!(children[1].expect_integer().unwrap(), 5);
    assert!(children[0].expect_keyword().is_err());
}

// ---- decision 5: ParseErrorCode::name() ----------------------------------

#[test]
fn error_code_names_are_stable_snake_case_strings() {
    use ParseErrorCode::*;
    let cases: Vec<(ParseErrorCode, &str)> = vec![
        (UnexpectedEof, "unexpected_eof"),
        (UnbalancedParen, "unbalanced_paren"),
        (UnterminatedString, "unterminated_string"),
        (UnterminatedBlockComment, "unterminated_block_comment"),
        (InvalidAtom, "invalid_atom"),
        (UnknownOption, "unknown_option"),
        (DuplicateOption, "duplicate_option"),
        (MissingOptionValue, "missing_option_value"),
        (OddArguments, "odd_arguments"),
    ];
    for (code, name) in cases {
        assert_eq!(code.name(), name);
    }
    // limit code carries a kind but its name is stable.
    assert_eq!(
        ParseErrorCode::LimitExceeded(s_expr_core::LimitKind::Depth).name(),
        "limit_exceeded"
    );
}

// ---- decision 4: cursor atom_at / in_string_at ---------------------------

#[test]
fn atom_at_nested_end_inclusive_and_error_leaf() {
    // (a (b "s"))
    let src = "(a (b \"s\"))";
    let nodes = parse(src).expect("parse");
    // byte 4 is on `b` inside inner list
    let n = atom_at(&nodes, 4).expect("atom at b");
    assert_eq!(n.as_symbol(), Some("b"));
    // end-inclusive: byte right after b (index 5 is space) still within b span
    let n = atom_at(&nodes, 5).expect("end inclusive");
    assert_eq!(n.as_symbol(), Some("b"));
    // string atom
    let s = atom_at(&nodes, 7).expect("string atom");
    assert_eq!(s.as_string(), Some("s"));
    // outside all leaves
    assert!(atom_at(&nodes, 999).is_none());
}

#[test]
fn atom_at_returns_error_leaf() {
    let src = "\"a\\q";
    let rec = parse_recovering(src, &DialectConfig::default());
    assert!(matches!(rec.nodes[0].expr, Expr::Error(_)));
    let n = atom_at(&rec.nodes, 1).expect("error leaf");
    assert!(matches!(n.expr, Expr::Error(_)));
}

#[test]
fn in_string_at_true_only_inside_string() {
    let src = "(a \"hello\" b)";
    let nodes = parse(src).expect("parse");
    // inside the string literal bytes
    assert!(in_string_at(&nodes, 5));
    assert!(in_string_at(&nodes, 8));
    // on symbol a
    assert!(!in_string_at(&nodes, 1));
    // outside
    assert!(!in_string_at(&nodes, 999));
}

// ---- decision 6: lossless formatter with kozo-shaped tables --------------

static RELATION_ORDER: &[(&str, OrderSpec)] = &[(
    "relation",
    OrderSpec {
        known: &["columns", "key", "stored"],
        placement: MissingPlacement::Tail,
        missing_order: MissingOrder::Source,
    },
)];

fn kozo_tables() -> LangTables {
    LangTables {
        classes: Classes {
            flags: &["stored"],
            write_forms: &[],
            variadic_options: &[],
            pair_list_keywords: &["order"],
        },
        ordering: OrderingRules {
            orders: RELATION_ORDER,
            sort_imports: false,
            ..OrderingRules::default()
        },
        force_break_heads: &["relation"],
        ..LangTables::default()
    }
}

#[test]
fn formatter_preserves_comment_and_applies_option_order() {
    // Source order is deliberately shuffled: stored (flag), key, columns.
    let src = "(relation t :stored :key (k) :columns ((k int))) ; tail\n";
    let config = FormatConfig::default();
    let out = format_lossless_with(src, &DialectConfig::default(), &config, &kozo_tables())
        .expect("lossless format returns output");

    // comment preserved
    assert!(out.contains("; tail"), "comment lost: {out}");
    // option order applied: columns before key before stored
    let pos = |needle: &str| {
        out.find(needle)
            .unwrap_or_else(|| panic!("missing {needle} in {out}"))
    };
    let c = pos(":columns");
    let k = pos(":key");
    let s = pos(":stored");
    assert!(c < k && k < s, "order not applied: {out}");
}

#[test]
fn formatter_lossless_preserves_error_text() {
    // malformed input: default (non-strict) preserves error source text.
    let src = "(a \"bad\\q rest)";
    let config = FormatConfig {
        strict_errors: false,
        ..FormatConfig::default()
    };
    let out = format_lossless_with(
        src,
        &DialectConfig::default(),
        &config,
        &LangTables::default(),
    );
    assert!(out.is_some(), "lossless default must not refuse errors");
    let text = out.unwrap();
    // The raw error piece survives verbatim, not just one token of it.
    assert!(text.contains("bad"), "error text lost: {text}");
    assert!(text.contains("\\q"), "error escape lost: {text}");
    assert!(text.contains("rest"), "error tail lost: {text}");
}

#[test]
fn formatter_strict_returns_none_on_errors() {
    let src = "(a \"unterminated";
    let config = FormatConfig {
        strict_errors: true,
        ..FormatConfig::default()
    };
    let out = format_lossless_with(
        src,
        &DialectConfig::default(),
        &config,
        &LangTables::default(),
    );
    assert!(out.is_none(), "strict mode must return None with errors");
}

#[test]
fn formatter_default_entry_point_works() {
    let out = format_lossless("(a 1 b)").expect("default format returns output");
    assert!(out.contains("(a 1 b)"), "unexpected output: {out}");
    assert!(out.ends_with('\n'), "default config adds final newline");
}

#[test]
fn formatter_crlf_line_ending_is_applied() {
    let src = "(a 1 b)";
    let config = FormatConfig {
        line_ending: LineEnding::CrLf,
        ..FormatConfig::default()
    };
    let out = format_lossless_with(
        src,
        &DialectConfig::default(),
        &config,
        &LangTables::default(),
    )
    .expect("format");
    assert!(out.contains("\r\n"), "expected CRLF output: {out:?}");
    // Every LF must be part of a CRLF pair (no bare LF).
    let bytes = out.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'\n' {
            assert!(i > 0 && bytes[i - 1] == b'\r', "bare LF at {i}: {out:?}");
        }
    }
}

#[test]
fn formatter_final_newline_false_strips_trailing_newline() {
    let src = "(a 1 b)\n\n";
    let config = FormatConfig {
        final_newline: false,
        ..FormatConfig::default()
    };
    let out = format_lossless_with(
        src,
        &DialectConfig::default(),
        &config,
        &LangTables::default(),
    )
    .expect("format");
    assert!(
        !out.ends_with('\n'),
        "trailing newline not stripped: {out:?}"
    );
}

#[test]
fn formatter_clean_input_is_idempotent() {
    let src = "(relation t :columns ((k int)) :key (k) :stored)\n";
    let config = FormatConfig::default();
    let tables = kozo_tables();
    let once = format_lossless_with(src, &DialectConfig::default(), &config, &tables)
        .expect("clean formats");
    let twice = format_lossless_with(&once, &DialectConfig::default(), &config, &tables)
        .expect("idempotent format");
    // Formatting already-formatted text is byte-stable.
    assert_eq!(once, twice, "formatter is not idempotent");
    assert!(twice.contains(":columns"));
    assert!(twice.contains(":key"));
    assert!(twice.contains(":stored"));
}

#[test]
fn formatter_reorder_moves_interleaved_comment_with_its_option() {
    // A line comment follows `:stored` inside the reordered suffix. Reordering
    // must not detach it: the comment is re-attached to its option and printed
    // after `:stored` in the reordered output.
    let src = "(relation t :stored ; keep me\n :key (k) :columns ((k int)))\n";
    let config = FormatConfig::default();
    let out = format_lossless_with(src, &DialectConfig::default(), &config, &kozo_tables())
        .expect("lossless format returns output");

    assert!(out.contains("; keep me"), "interleaved comment lost: {out}");
    let pos = |needle: &str| {
        out.find(needle)
            .unwrap_or_else(|| panic!("missing {needle} in {out}"))
    };
    let c = pos(":columns");
    let k = pos(":key");
    let s = pos(":stored");
    let cm = pos("; keep me");
    // Options are reordered to columns, key, stored despite the comment.
    assert!(
        c < k && k < s,
        "order not applied with comment present: {out}"
    );
    // The comment travels with `:stored` and is printed after that option.
    assert!(s < cm, "comment should follow its option: {out}");
}

#[test]
fn formatter_pair_list_keyword_forces_structural_break() {
    // `order` is a configured pair-list keyword. A short pair-list value still
    // lays out structurally: the enclosing form breaks onto multiple lines and
    // the nested value text is preserved.
    let src = "(query q :order ((a 1) (b 2)))\n";
    let config = FormatConfig::default();
    let out = format_lossless_with(src, &DialectConfig::default(), &config, &kozo_tables())
        .expect("format");
    assert!(out.contains(":order"), "missing option: {out}");
    assert!(out.contains("((a 1) (b 2))"), "pair value changed: {out}");
    assert!(
        out.lines().count() > 1,
        "expected structural break for pair-list value: {out}"
    );
}

// ---- numeric edge cases (review point 10) --------------------------------

#[test]
fn unsigned_zero_and_leading_plus_are_symbols_or_unsigned() {
    let d = dialect_with(|c| c.uint_suffix = true);
    // 0u is a valid unsigned zero.
    assert_eq!(only_atom("0u", &d), AtomKind::Unsigned(0));
    // An explicit '+' sign is not part of the unsigned grammar; the whole
    // token falls through to a symbol rather than parsing as unsigned.
    assert_eq!(only_atom("+1u", &d), AtomKind::Symbol("+1u".into()));
}

#[test]
fn radix_overflow_and_malformed_fall_through_to_symbol() {
    let d = dialect_with(|c| c.radix_integers = true);
    // One below i64::MIN magnitude overflows signed parsing -> symbol.
    let over = "-0x8000000000000001";
    assert_eq!(only_atom(over, &d), AtomKind::Symbol(over.into()));
    // Malformed binary digit text is not a radix integer.
    assert_eq!(only_atom("0b2", &d), AtomKind::Symbol("0b2".into()));
    // Empty radix payload is a symbol.
    assert_eq!(only_atom("0x", &d), AtomKind::Symbol("0x".into()));
}

// ---- json round-trip for new atom kinds (review point 8) -----------------

#[cfg(feature = "json")]
#[test]
fn json_round_trips_unsigned_parameter_word() {
    use s_expr_core::{expr_to_value, value_to_expr};

    let atoms = [
        AtomKind::Unsigned(42),
        AtomKind::Parameter("$p".into()),
        AtomKind::Word("null".into()),
    ];
    for atom in &atoms {
        let expr = Expr::Atom(atom.clone());
        let value = expr_to_value(&expr);
        let back = value_to_expr(&value).expect("decode");
        match (&back, atom) {
            (Expr::Atom(a), want) => assert_eq!(a, want),
            other => panic!("expected atom back, got {other:?}"),
        }
    }
}

// ---- context layout hooks (ADR 0002) -------------------------------------

use s_expr_core::{BreakRule, HeaderRange, LayoutCtx, LayoutHooks};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Hook driven by test closures so each case supplies only the policy it
/// exercises. Call counters verify the machine actually invokes the hook.
struct TestHooks {
    break_calls: AtomicUsize,
    header_calls: AtomicUsize,
    force_break_head: &'static str,
    force_flat_head: &'static str,
    header_one_head: &'static str,
}

impl LayoutHooks for TestHooks {
    fn break_decision(&self, ctx: &LayoutCtx<'_>) -> BreakRule {
        self.break_calls.fetch_add(1, Ordering::SeqCst);
        if ctx.head() == self.force_break_head {
            BreakRule::ForceMultiLine
        } else if ctx.head() == self.force_flat_head {
            BreakRule::ForceFlat
        } else {
            BreakRule::Auto
        }
    }

    fn header_range(&self, ctx: &LayoutCtx<'_>) -> Option<HeaderRange> {
        self.header_calls.fetch_add(1, Ordering::SeqCst);
        if ctx.head() == self.header_one_head {
            Some(HeaderRange { token_count: 1 })
        } else {
            None
        }
    }
}

fn format_with_hooks(src: &str, hooks: &'static TestHooks, width: usize) -> String {
    let tables = LangTables {
        hooks: Some(hooks),
        ..LangTables::default()
    };
    let config = FormatConfig {
        max_width: width,
        ..FormatConfig::default()
    };
    format_lossless_with(src, &DialectConfig::default(), &config, &tables)
        .expect("format with hooks")
}

#[test]
fn hook_force_multi_line_breaks_a_flat_form() {
    static HOOKS: TestHooks = TestHooks {
        break_calls: AtomicUsize::new(0),
        header_calls: AtomicUsize::new(0),
        force_break_head: "m",
        force_flat_head: "",
        header_one_head: "",
    };
    // Fits easily on one line with the default width.
    let out = format_with_hooks("(m :a 1 :b 2)", &HOOKS, 100);
    assert!(out.contains('\n'), "expected forced break, got: {out}");
    assert!(HOOKS.break_calls.load(Ordering::SeqCst) > 0);
}

#[test]
fn hook_force_flat_keeps_high_option_count_on_one_line() {
    static HOOKS: TestHooks = TestHooks {
        break_calls: AtomicUsize::new(0),
        header_calls: AtomicUsize::new(0),
        force_break_head: "",
        force_flat_head: "q",
        header_one_head: "",
    };
    // Five keyword options trigger the generic break threshold; ForceFlat
    // overrides it while the form still fits the wide config.
    let src = "(q :a 1 :b 2 :c 3 :d 4 :e 5)";
    let out = format_with_hooks(src, &HOOKS, 200);
    let body = out.trim_end_matches('\n');
    assert_eq!(body, src, "ForceFlat should keep the form on one line");
}

#[test]
fn hook_header_range_changes_header_extent() {
    static HOOKS: TestHooks = TestHooks {
        break_calls: AtomicUsize::new(0),
        header_calls: AtomicUsize::new(0),
        force_break_head: "m",
        force_flat_head: "",
        header_one_head: "m",
    };
    // Forced multi-line; header_range=1 makes the binding atom `b` print as
    // the first indented entry instead of staying on the header line.
    let out = format_with_hooks("(m b :a 1)", &HOOKS, 100);
    assert!(HOOKS.header_calls.load(Ordering::SeqCst) > 0);
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines.iter().any(|l| l.trim_start() == "b"),
        "binding atom should move to its own indented line: {out}"
    );
}

// ---- data-driven context rules and thresholds (ADR 0002) -----------------

use s_expr_core::{ClauseBody, ValueBreak, ValueContextRule};

fn format_with_tables(src: &str, tables: LangTables, width: usize) -> String {
    let config = FormatConfig {
        max_width: width,
        ..FormatConfig::default()
    };
    format_lossless_with(src, &DialectConfig::default(), &config, &tables)
        .expect("format with tables")
}

static WIDGET_ITEMS_RULE: &[ValueContextRule] = &[ValueContextRule::new(
    "widget",
    "items",
    ValueBreak::AlwaysNonEmpty,
)];

#[test]
fn value_context_always_non_empty_breaks_value_list() {
    // Without a rule, a short value list stays on one line (ignoring the
    // trailing newline the printer always adds).
    let src = "(widget :items (a b))";
    let plain = format_with_tables(src, LangTables::default(), 200);
    assert!(
        !plain.trim_end_matches('\n').contains('\n'),
        "baseline should be flat: {plain}"
    );

    // The (widget, items) context forces a break whenever the value list has
    // children. Generic fake names only; the crate knows no vocabulary.
    let tables = LangTables {
        value_contexts: WIDGET_ITEMS_RULE,
        ..LangTables::default()
    };
    let out = format_with_tables(src, tables, 200);
    assert!(
        out.trim_end_matches('\n').contains('\n'),
        "context rule should force an internal break: {out}"
    );
}

#[test]
fn keyword_option_threshold_table_overrides_default() {
    // Two keyword options: generic threshold is 5, so default stays flat.
    // A per-head threshold of 2 is a breaking hint only: at width 200 the
    // short form fits and stays flat regardless of option count (owner
    // ruling — a short form never breaks by count alone). At width 10 the
    // flat text overflows and the threshold applies, so the form breaks.
    let src = "(gadget :a 1 :b 2)";
    let plain = format_with_tables(src, LangTables::default(), 200);
    assert!(
        !plain.trim_end_matches('\n').contains('\n'),
        "baseline should be flat: {plain}"
    );

    let tables = LangTables {
        break_if_keyword_options_at_least: &[("gadget", 2)],
        ..LangTables::default()
    };
    let fits = format_with_tables(src, tables.clone(), 200);
    assert!(
        !fits.trim_end_matches('\n').contains('\n'),
        "threshold form that fits must stay flat: {fits}"
    );
    let narrow = format_with_tables(src, tables, 10);
    assert!(
        narrow.trim_end_matches('\n').contains('\n'),
        "threshold form that overflows must break: {narrow}"
    );
}

#[test]
fn header_binding_atoms_table_keeps_two_bindings_in_header() {
    // Default header keeps at most one extra simple atom. The table grants
    // two for head "panel"; force a break so header/entry lines are visible.
    let src = "(panel one two :a 1)";
    let tables = LangTables {
        force_break_heads: &["panel"],
        header_binding_atoms: &[("panel", 2)],
        ..LangTables::default()
    };
    let out = format_with_tables(src, tables, 200);
    let header_line = out.lines().next().unwrap_or("");
    assert!(
        header_line.contains("one") && header_line.contains("two"),
        "both binding atoms should stay on the header line: {out}"
    );
}

struct BodyHook;
impl LayoutHooks for BodyHook {
    fn write_body_clause(&self, _write_head: &str, clause_head: &str) -> ClauseBody {
        match clause_head {
            "yield" => ClauseBody::Body,
            "plain" => ClauseBody::NotBody,
            _ => ClauseBody::Generic,
        }
    }
}

#[test]
fn write_body_hook_adds_consumer_body_vocabulary() {
    static HOOK: BodyHook = BodyHook;
    // `yield` is not generic body structure, but the hook marks its clause as
    // a body clause for write forms, so the write form breaks.
    let src = "(insert :rows (yield 1))";
    let tables = LangTables {
        classes: Classes {
            write_forms: &["insert"],
            variadic_options: &["rows"],
            ..Classes::default()
        },
        hooks: Some(&HOOK),
        ..LangTables::default()
    };
    let out = format_with_tables(src, tables, 200);
    assert!(
        out.trim_end_matches('\n').contains('\n'),
        "write-body hook should force an internal break: {out}"
    );
}

#[test]
fn write_body_hook_not_body_suppresses_generic_guess() {
    static HOOK: BodyHook = BodyHook;
    // `plain` is explicitly NotBody: the generic structural guess for that
    // clause must not force a break through the hook.
    let src = "(insert :rows (plain :a 1))";
    let tables = LangTables {
        classes: Classes {
            write_forms: &["insert"],
            variadic_options: &["rows"],
            ..Classes::default()
        },
        hooks: Some(&HOOK),
        ..LangTables::default()
    };
    let out = format_with_tables(src, tables, 200);
    assert!(
        !out.trim_end_matches('\n').contains('\n'),
        "NotBody clause should not force a break: {out}"
    );
}

// ---- declarative ordering engine (ADR 0003) ------------------------------

use s_expr_core::{MissingOrder, MissingPlacement, OrderSpec, ValueLayout, order_entries};

/// A minimal named entry: `(name, id)`. `name == ""` means unnamed.
#[derive(Clone)]
struct Row(&'static str, usize);

fn run(mut rows: Vec<Row>, spec: &OrderSpec) -> Vec<String> {
    order_entries(
        &mut rows,
        |r| if r.0.is_empty() { None } else { Some(r.0) },
        spec,
    );
    rows.iter().map(|r| format!("{}:{}", r.0, r.1)).collect()
}

#[test]
fn order_tail_known_then_missing_source_then_unnamed() {
    let spec = OrderSpec {
        known: &["b", "a"],
        placement: MissingPlacement::Tail,
        missing_order: MissingOrder::Source,
    };
    // source: unknown x, a, unnamed, b, unknown y
    let rows = vec![
        Row("x", 1),
        Row("a", 2),
        Row("", 3),
        Row("b", 4),
        Row("y", 5),
    ];
    // known ranked: b,a ; missing named source: x,y ; unnamed last.
    assert_eq!(run(rows, &spec), vec!["b:4", "a:2", "x:1", "y:5", ":3"]);
}

#[test]
fn order_head_places_missing_block_first() {
    let spec = OrderSpec {
        known: &["a"],
        placement: MissingPlacement::Head,
        missing_order: MissingOrder::Source,
    };
    let rows = vec![Row("a", 1), Row("z", 2), Row("m", 3)];
    assert_eq!(run(rows, &spec), vec!["z:2", "m:3", "a:1"]);
}

#[test]
fn order_missing_alphabetic_inside_block() {
    let spec = OrderSpec {
        known: &["a"],
        placement: MissingPlacement::Tail,
        missing_order: MissingOrder::Alphabetic,
    };
    let rows = vec![
        Row("a", 1),
        Row("zebra", 2),
        Row("apple", 3),
        Row("mango", 4),
    ];
    // known first, then missing sorted by name: apple, mango, zebra.
    assert_eq!(
        run(rows, &spec),
        vec!["a:1", "apple:3", "mango:4", "zebra:2"]
    );
}

#[test]
fn order_preserve_keeps_unknown_near_source_anchor() {
    let spec = OrderSpec {
        known: &["a", "b"],
        placement: MissingPlacement::Preserve,
        missing_order: MissingOrder::Source,
    };
    // x is before any known (anchor 0); y is between a and b (anchor 1).
    let rows = vec![Row("x", 1), Row("a", 2), Row("y", 3), Row("b", 4)];
    let out = run(rows, &spec);
    // Known emit in rank order a,b; others merge at anchors. Anchor 0 holds x,
    // anchor 1 holds y. Result keeps x first, then a, then y, then b.
    assert_eq!(out, vec!["x:1", "a:2", "y:3", "b:4"]);
}

#[test]
fn order_duplicate_known_first_occurrence_wins() {
    let spec = OrderSpec {
        known: &["a", "a", "b"],
        placement: MissingPlacement::Tail,
        missing_order: MissingOrder::Source,
    };
    let rows = vec![Row("b", 1), Row("a", 2)];
    // a rank 0, b rank 2 (first occurrence positions); order a then b.
    assert_eq!(run(rows, &spec), vec!["a:2", "b:1"]);
}

#[test]
fn order_empty_known_alphabetic_sorts_all_named() {
    let spec = OrderSpec {
        known: &[],
        placement: MissingPlacement::Tail,
        missing_order: MissingOrder::Alphabetic,
    };
    let rows = vec![Row("b", 1), Row("a", 2), Row("", 3)];
    // No known list: placement ignored; named sort alphabetic, unnamed last.
    assert_eq!(run(rows, &spec), vec!["a:2", "b:1", ":3"]);
}

#[test]
fn value_context_rule_builder_sets_layout() {
    let rule = ValueContextRule::new("query", "order_by", ValueBreak::ChildrenMoreThan(2))
        .with_layout(ValueLayout::Pairs);
    assert_eq!(rule.parent_head, "query");
    assert_eq!(rule.keyword, "order_by");
    assert_eq!(rule.break_rule, ValueBreak::ChildrenMoreThan(2));
    assert_eq!(rule.layout, ValueLayout::Pairs);
}

#[test]
fn deprecated_option_order_bridge_matches_tail_spec() {
    // The bridge translates option_order to a tail/source OrderSpec. Verify the
    // translation order directly through the public ordering lookup is not
    // possible without tables; instead assert the engine result for the same
    // known list equals tail/source behavior.
    let spec = OrderSpec {
        known: &["columns", "key", "stored"],
        placement: MissingPlacement::Tail,
        missing_order: MissingOrder::Source,
    };
    let rows = vec![
        Row("stored", 1),
        Row("columns", 2),
        Row("key", 3),
        Row("extra", 4),
    ];
    assert_eq!(
        run(rows, &spec),
        vec!["columns:2", "key:3", "stored:1", "extra:4"]
    );
}

// ---- complex and ambiguous ordering cases (ADR 0003 review) --------------

#[test]
fn order_empty_and_single_element_are_noop() {
    let spec = OrderSpec {
        known: &["a"],
        placement: MissingPlacement::Tail,
        missing_order: MissingOrder::Source,
    };
    let empty: Vec<Row> = vec![];
    assert_eq!(run(empty, &spec), Vec::<String>::new());

    let single = vec![Row("z", 1)];
    assert_eq!(run(single, &spec), vec!["z:1"]);
}

#[test]
fn order_all_unnamed_keeps_source_order() {
    let spec = OrderSpec {
        known: &["a"],
        placement: MissingPlacement::Head,
        missing_order: MissingOrder::Alphabetic,
    };
    // No named entries: placement and alphabetic must not move unnamed rows.
    let rows = vec![Row("", 1), Row("", 2), Row("", 3)];
    assert_eq!(run(rows, &spec), vec![":1", ":2", ":3"]);
}

#[test]
fn order_head_keeps_unnamed_last_after_known() {
    // Head moves missing named first, but unnamed are a separate class and
    // stay last, after known. This pins the three-class precedence.
    let spec = OrderSpec {
        known: &["a"],
        placement: MissingPlacement::Head,
        missing_order: MissingOrder::Source,
    };
    let rows = vec![Row("a", 1), Row("m", 2), Row("", 3), Row("z", 4)];
    // missing named block (m,z) -> known (a) -> unnamed.
    assert_eq!(run(rows, &spec), vec!["m:2", "z:4", "a:1", ":3"]);
}

#[test]
fn order_tail_alphabetic_unknown_then_unnamed_source() {
    // Unknown named sort alphabetically; unnamed are not sorted and keep
    // source order at the very end, even when alphabetic is requested.
    let spec = OrderSpec {
        known: &["k"],
        placement: MissingPlacement::Tail,
        missing_order: MissingOrder::Alphabetic,
    };
    let rows = vec![
        Row("k", 1),
        Row("zeta", 2),
        Row("", 3),
        Row("alpha", 4),
        Row("", 5),
    ];
    // known k; named missing alpha,zeta; unnamed source :3,:5.
    assert_eq!(
        run(rows, &spec),
        vec!["k:1", "alpha:4", "zeta:2", ":3", ":5"]
    );
}

#[test]
fn order_preserve_unknown_after_all_known_anchor() {
    // Unknown trailing all known: anchor == known count; it stays after the
    // ranked known block, unnamed last.
    let spec = OrderSpec {
        known: &["a", "b"],
        placement: MissingPlacement::Preserve,
        missing_order: MissingOrder::Source,
    };
    let rows = vec![Row("b", 1), Row("a", 2), Row("zzz", 3), Row("", 4)];
    // known rank a,b; zz anchor 2 (after both known); unnamed last.
    assert_eq!(run(rows, &spec), vec!["a:2", "b:1", "zzz:3", ":4"]);
}

#[test]
fn order_preserve_unknown_before_first_known_stays_first() {
    // Leading unknown has anchor 0 and must remain before the ranked known
    // entries; it is not moved to a tail block.
    let spec = OrderSpec {
        known: &["a", "b"],
        placement: MissingPlacement::Preserve,
        missing_order: MissingOrder::Source,
    };
    let rows = vec![Row("lead", 1), Row("b", 2), Row("a", 3)];
    assert_eq!(run(rows, &spec), vec!["lead:1", "a:3", "b:2"]);
}

#[test]
fn order_preserve_ignores_alphabetic_and_keeps_source() {
    // Preserve fixes unknown entries to source neighborhoods; Alphabetic is
    // incompatible and must be ignored (no sort, no panic).
    let spec = OrderSpec {
        known: &["a"],
        placement: MissingPlacement::Preserve,
        missing_order: MissingOrder::Alphabetic,
    };
    let rows = vec![Row("zeta", 1), Row("a", 2), Row("alpha", 3)];
    // zeta anchor 0, a known, alpha anchor 1 (after a in source). Preserve
    // merge keeps source neighborhoods regardless of alphabetic request.
    assert_eq!(run(rows, &spec), vec!["zeta:1", "a:2", "alpha:3"]);
}

#[test]
fn order_stable_for_equal_rank_and_missing() {
    // Equal keys cannot occur for distinct known names, but unknown named
    // entries are all "missing" and must keep source order under Source.
    let spec = OrderSpec {
        known: &["a"],
        placement: MissingPlacement::Tail,
        missing_order: MissingOrder::Source,
    };
    let rows = vec![Row("a", 1), Row("same", 2), Row("same", 3), Row("same", 4)];
    assert_eq!(run(rows, &spec), vec!["a:1", "same:2", "same:3", "same:4"]);
}

#[test]
fn ordering_rules_exact_match_then_wildcard_then_bridge() {
    use s_expr_core::OrderingRules;

    // Exact row wins over wildcard regardless of table order.
    static RULES_ROWS: &[(&str, OrderSpec)] = &[
        (
            "*",
            OrderSpec {
                known: &["w"],
                placement: MissingPlacement::Head,
                missing_order: MissingOrder::Source,
            },
        ),
        (
            "form",
            OrderSpec {
                known: &["x"],
                placement: MissingPlacement::Tail,
                missing_order: MissingOrder::Source,
            },
        ),
    ];
    let rules = OrderingRules {
        orders: RULES_ROWS,
        ..OrderingRules::default()
    };
    let got = rules.order_for("form").expect("exact or wildcard");
    assert_eq!(got.known, &["x"]);

    // No exact row: wildcard applies.
    let got = rules.order_for("other").expect("wildcard");
    assert_eq!(got.known, &["w"]);
    assert_eq!(got.placement, MissingPlacement::Head);

    // No orders at all: deprecated option_order bridge yields tail/source.
    #[allow(deprecated)]
    let bridged = OrderingRules {
        option_order: &[("legacy", &["first", "second"])],
        ..OrderingRules::default()
    };
    let got = bridged.order_for("legacy").expect("bridge");
    assert_eq!(got.known, &["first", "second"]);
    assert_eq!(got.placement, MissingPlacement::Tail);
    assert_eq!(got.missing_order, MissingOrder::Source);
    assert!(bridged.order_for("absent").is_none());
}

#[cfg(feature = "json")]
#[test]
fn json_brace_list_error_names_tag() {
    use s_expr_core::value_to_expr;

    // `listbrace` payload must be an array; a string payload fails decoding
    // and the error must name the `listbrace` tag, not the generic `list`.
    let value: serde_json::Value =
        serde_json::from_str(r#"{"listbrace": "not-an-array"}"#).expect("valid json");
    let err = value_to_expr(&value).expect_err("expected type error");
    assert!(
        err.0.contains("listbrace"),
        "error should name listbrace tag, got: {}",
        err.0
    );
}

// ---- body flow and fit-or-preserve layout (ADR 0003 follow-up) ----------

static BODY_RULE_HEADS: &[&str] = &["rule"];

fn body_tables() -> LangTables {
    LangTables {
        body_clause_heads: BODY_RULE_HEADS,
        ..LangTables::default()
    }
}

#[test]
fn single_body_clause_hangs_on_header_line() {
    let src = "(rule f.1 (f :x 1))\n";
    let out = format_with_tables(src, body_tables(), 200);
    assert!(
        !out.trim_end_matches('\n').contains('\n'),
        "one short clause should stay on one line: {out}"
    );
}

#[test]
fn multiple_body_clauses_flow_one_per_line() {
    let src = "(rule j.1 (j :x x) (e :a x) (e :a y))\n";
    let out = format_with_tables(src, body_tables(), 200);
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines.len() >= 4, "expected header + 3 clauses, got:\n{out}");
    assert!(out.contains("(j :x x)"));
    assert!(out.contains("(e :a x)"));
    assert!(out.contains("(e :a y)"));
}

#[test]
fn ordering_spec_does_not_force_short_form_multiline() {
    // Having an order row sorts options but must not break a short form.
    static ORD: &[(&str, OrderSpec)] = &[(
        "query",
        OrderSpec {
            known: &["from", "limit"],
            placement: MissingPlacement::Tail,
            missing_order: MissingOrder::Source,
        },
    )];
    let tables = LangTables {
        ordering: OrderingRules {
            orders: ORD,
            ..OrderingRules::default()
        },
        ..LangTables::default()
    };
    let src = "(query q :from member)\n";
    let out = format_with_tables(src, tables, 200);
    assert!(
        !out.trim_end_matches('\n').contains('\n'),
        "ordered but short query should stay flat: {out}"
    );
}

static FIT_COLUMNS: &[ValueContextRule] = &[ValueContextRule::new(
    "relation",
    "columns",
    ValueBreak::FitOrPreserveLines,
)];

fn fit_tables() -> LangTables {
    LangTables {
        value_contexts: FIT_COLUMNS,
        ..LangTables::default()
    }
}

#[test]
fn fit_or_preserve_keeps_short_flat_value_on_one_line() {
    let src = "(relation r :columns ((a int) (b int)) :stored)\n";
    let out = format_with_tables(src, fit_tables(), 200);
    // No forced per-child break from child count; the value may stay compact.
    let columns_line = out.lines().find(|l| l.contains(":columns")).unwrap_or("");
    assert!(
        columns_line.contains("((a int) (b int))"),
        "short flat columns should stay inline: {out}"
    );
}

#[test]
fn fit_or_preserve_breaks_when_source_already_multiline() {
    // The author's physical line break between value children selects the
    // one-per-line value strategy; output is idempotent.
    let src = "(relation r :columns (\n    (a int)\n    (b int)\n  ) :stored)\n";
    let once = format_with_tables(src, fit_tables(), 200);
    let twice = format_with_tables(&once, fit_tables(), 200);
    assert_eq!(once, twice, "preserve layout must be idempotent:\n{once}");
    let a_own_line = once
        .lines()
        .any(|l| l.contains("(a int)") && !l.contains(":columns"));
    assert!(a_own_line, "expected (a int) on its own line:\n{once}");
    assert!(once.contains("(b int)"), "children preserved:\n{once}");
}

#[test]
fn fit_or_preserve_trailing_comment_keeps_child_line_and_breaks() {
    // A trailing line comment after a value child forces vertical layout and
    // stays attached to that child's line, not moved to the closing paren.
    let src = "(relation r :columns ((a int) ; col a\n (b int)) :stored)\n";
    let once = format_with_tables(src, fit_tables(), 200);
    let twice = format_with_tables(&once, fit_tables(), 200);
    assert_eq!(once, twice, "comment layout must be idempotent:\n{once}");
    assert!(once.contains("; col a"), "comment preserved:\n{once}");
    let comment_line = once.lines().find(|l| l.contains("; col a")).unwrap_or("");
    assert!(
        comment_line.contains("(a int)"),
        "comment should stay on the (a int) line: {comment_line}\nfull:\n{once}"
    );
}
