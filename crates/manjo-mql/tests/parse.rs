//! The lexer and parser, through the public `parse`.

use manjo_core::{Comparator, Float, Value};
use manjo_mql::ast::{
    Clause, Direction, Document, ElementKind, Operand, Predicate, Read, StepKind, ValueExpr, Write,
};
use manjo_mql::{Code, Diagnostic, parse, position};
use proptest::prelude::*;

fn read(source: &str) -> Read {
    match parse(source) {
        Ok(Document::Read(read)) => read,
        other => panic!("{source:?} should be a read, got {other:?}"),
    }
}
fn write(source: &str) -> Write {
    match parse(source) {
        Ok(Document::Write(write)) => write,
        other => panic!("{source:?} should be a write, got {other:?}"),
    }
}
fn refused(source: &str) -> Diagnostic {
    match parse(source) {
        Err(diagnostic) => diagnostic,
        Ok(document) => panic!("{source:?} should be refused, got {document:?}"),
    }
}
/// The code, and the source text its span covers.
fn fault(source: &str) -> (Code, &str) {
    let diagnostic = refused(source);
    (
        diagnostic.code,
        &source[diagnostic.span.start..diagnostic.span.end],
    )
}
/// The literal on the right of `where p.x = …`.
fn literal(text: &str) -> Value {
    let read = read(&format!("find p: T\nwhere p.x = {text}\nshow p.x"));
    let Clause::Where(Predicate::Compare {
        right: Operand::Value(value),
        ..
    }) = &read.clauses[0]
    else {
        panic!("not a comparison with a value");
    };
    match value {
        ValueExpr::Literal(value, _) => value.clone(),
        ValueExpr::Parameter(name) => panic!("a parameter {name:?}"),
    }
}

#[test]
fn a_read_keeps_its_clauses_in_order() {
    let read = read(
        "find dependency: Service\n\
         where dependency.key = $service_key\n\
         follow dependency through link: DEPENDS_ON from consumer: Service\n\
         follow consumer through OWNS to owner: Team\n\
         show consumer._id, owner.name as team\n\
         take 50 after $cursor\n",
    );
    assert_eq!(read.find.alias.text, "dependency");
    assert_eq!(read.find.type_name.text, "Service");
    let [
        Clause::Where(_),
        Clause::Follow(first),
        Clause::Follow(second),
    ] = &read.clauses[..]
    else {
        panic!("{:?}", read.clauses);
    };
    assert_eq!(
        first.edge_alias.as_ref().map(|n| n.text.as_str()),
        Some("link")
    );
    assert_eq!(
        (first.edge_type.text.as_str(), first.direction),
        ("DEPENDS_ON", Direction::From)
    );
    assert_eq!(second.edge_alias, None);
    assert_eq!(
        (second.direction, second.target.alias.text.as_str()),
        (Direction::To, "owner")
    );
    assert!(!read.distinct);
    assert_eq!(read.fields[0].property.property.text, "_id");
    assert_eq!(
        read.fields[1].rename.as_ref().map(|n| n.text.as_str()),
        Some("team")
    );
    let take = read.take.unwrap();
    assert_eq!(
        (take.count, take.after.unwrap().text.as_str()),
        (50, "cursor")
    );
}

#[test]
fn distinct_is_recorded() {
    assert!(read("find p: T\nshow distinct p.x\ntake 5").distinct);
}

#[test]
fn a_write_keeps_every_step() {
    let write = write(
        "write\n\
         add d: User\n\
         node a: User by _id = $id\n\
         edge e: KNOWS by _id = \"7\"\n\
         connect d through k: KNOWS to a\n\
         set d.name = \"Dana\", d.age = 3\n\
         clear d.age\n\
         require a.age = 30 and a.name is present\n\
         remove edge e\n\
         remove node a with edges\n\
         remove node d\n\
         show d._id, k._id\n\
         end",
    );
    let kinds: Vec<_> = write.steps.iter().map(|step| &step.kind).collect();
    assert!(matches!(kinds[0], StepKind::Add(_)));
    assert!(matches!(
        kinds[1],
        StepKind::Bind {
            kind: ElementKind::Node,
            ..
        }
    ));
    assert!(matches!(
        kinds[2],
        StepKind::Bind {
            kind: ElementKind::Edge,
            ..
        }
    ));
    assert!(matches!(kinds[3], StepKind::Connect { .. }));
    assert!(matches!(kinds[4], StepKind::Set(set) if set.len() == 2));
    assert!(matches!(kinds[5], StepKind::Clear(clear) if clear.len() == 1));
    assert!(matches!(kinds[6], StepKind::Require(Predicate::All(parts)) if parts.len() == 2));
    assert!(matches!(kinds[7], StepKind::RemoveEdge(_)));
    assert!(matches!(
        kinds[8],
        StepKind::RemoveNode {
            with_edges: true,
            ..
        }
    ));
    assert!(matches!(
        kinds[9],
        StepKind::RemoveNode {
            with_edges: false,
            ..
        }
    ));
    assert_eq!(write.show.len(), 2);
}

#[test]
fn lines_end_clauses_except_after_a_comma_or_inside_parentheses() {
    let spread = "\u{feff}# who\r\n\r\n  find p: User # every user\r\n\
                  where (p.age > 1\r\n  or p.age < 0\r\n)\r\n\
                  show p.name,\r\n\r\n       p.age\r\n\r\n";
    assert_eq!(read(spread).fields.len(), 2);
    assert_eq!(
        fault("find p: User show p.name"),
        (Code::SyntaxError, "show")
    );
}

#[test]
fn predicates_group_as_written() {
    let read = read("find p: T\nwhere not (p.a = 1 or p.b is missing) and p.c != p.d\nshow p.a");
    let Clause::Where(Predicate::All(parts)) = &read.clauses[0] else {
        panic!()
    };
    assert!(matches!(&parts[0], Predicate::Not(inner) if matches!(**inner, Predicate::Any(_))));
    assert!(matches!(
        &parts[1],
        Predicate::Compare {
            comparator: Comparator::NotEqual,
            right: Operand::Property(_),
            ..
        }
    ));
}

#[test]
fn literals_have_their_kind() {
    assert_eq!(literal("true"), Value::Bool(true));
    assert_eq!(literal("-9223372036854775808"), Value::Int(i64::MIN));
    assert_eq!(literal("1.5"), Value::Float(Float::new(1.5).unwrap()));
    assert_eq!(literal("2e3"), Value::Float(Float::new(2000.0).unwrap()));
    assert_eq!(literal("-0.0"), Value::Float(Float::new(0.0).unwrap()));
    assert_eq!(
        literal(r#""a\"\\\n\t\u{e9}""#),
        Value::String("a\"\\\n\té".into())
    );
}

#[test]
fn a_bad_token_is_q0002() {
    for text in [
        "9223372036854775808", // over i64
        "1e999",               // not finite
        "1.",
        "1.5.2",
        "12ab",
        "\"open",
        r#""\x""#,
        r#""\u{d800}""#, // a surrogate is not a scalar value
        r#""\u{1234567}""#,
        "\"a\tb\"",
        "?",
        "{",
        "$",
        "`",
        "``",
    ] {
        let source = format!("find p: T\nwhere p.x = {text}\nshow p.x");
        let diagnostic = refused(&source);
        assert_eq!(diagnostic.code, Code::BadToken, "{text:?}: {diagnostic:?}");
        assert_eq!(position(&source, diagnostic.span.start).0, 2, "{text:?}");
    }
}

#[test]
fn a_quoted_name_may_be_a_keyword_or_hold_spaces() {
    let read = read("find p: `from`\nshow p.`first ``name```");
    assert_eq!(read.find.type_name.text, "from");
    assert_eq!(read.fields[0].property.property.text, "first `name`");
}

#[test]
fn keywords_are_reserved_and_the_message_says_how_to_quote_one() {
    let diagnostic = refused("find p: User\nshow p.from");
    assert_eq!(diagnostic.code, Code::SyntaxError);
    assert!(
        diagnostic.message.contains("`from`"),
        "{}",
        diagnostic.message
    );
    assert_eq!(fault("find _p: User\nshow _p.x"), (Code::SyntaxError, "_p"));
    assert_eq!(
        fault("find p: User\nshow p.x as _y"),
        (Code::SyntaxError, "_y")
    );
}

#[test]
fn mixed_and_or_shows_both_readings() {
    let source = "find p: User\nwhere p.a = 1 and p.b = 2 or p.c = 3\nshow p.a";
    let diagnostic = refused(source);
    assert_eq!(diagnostic.code, Code::MixedAndOr);
    for reading in [
        "(p.a = 1 and p.b = 2) or p.c = 3",
        "p.a = 1 and (p.b = 2 or p.c = 3)",
    ] {
        assert!(
            diagnostic.message.contains(reading),
            "{}",
            diagnostic.message
        );
    }
}

#[test]
fn a_write_without_end_points_at_write() {
    assert_eq!(fault("write\nadd p: User\n"), (Code::MissingEnd, "write"));
}

#[test]
fn later_profile_syntax_names_the_profile() {
    for source in [
        "find p: User\nshow p.name\norder by p.name",
        "find p: User\nwhen p.x = 1\nshow p.name",
        "find p: User\nwhere p.name in $names\nshow p.name",
        "find p: User\nshow count(p)",
        "find p: User\nshow distinct p.name\ntake 1 after $cursor",
    ] {
        let diagnostic = refused(source);
        assert_eq!(
            diagnostic.code,
            Code::UnsupportedCapability,
            "{source:?}: {diagnostic:?}"
        );
        assert!(
            diagnostic.message.contains("mql.v0_2"),
            "{}",
            diagnostic.message
        );
    }
    // The words are not reserved in this profile.
    read("find order: User\nwhere order.in = 1\nshow order.count, order.when");
}

#[test]
fn familiar_shapes_from_other_languages_get_their_own_codes() {
    assert_eq!(
        fault("find p: User\nfollow p through KNOWS from User\nshow p.x").0,
        Code::AnonymousEndpoint
    );
    for source in [
        "find Service as dependency\nshow dependency.name",
        "find a: T\nfollow a through R to Service as b\nshow a.x",
        "write\nadd User as dana\nend",
    ] {
        assert_eq!(refused(source).code, Code::TypeFirstBinding, "{source:?}");
    }
    for source in [
        "find (p:User)\nshow p.name",
        "(p:User)-[:KNOWS]->(f)",
        "MATCH (p:User) RETURN p",
        "find p: User\nfollow (p)-[:KNOWS]->(f:User)\nshow p.name",
        "find p: User\nfollow p-[:KNOWS]->(f:User)\nshow p.name",
        "find p: User\nfollow p<-[:KNOWS]-(f:User)\nshow p.name",
    ] {
        assert_eq!(refused(source).code, Code::CypherSyntax, "{source:?}");
    }
}

#[test]
fn the_static_limits_are_enforced_at_their_edges() {
    let code = |source: &str| parse(source).map(|_| ()).map_err(|d| d.code);
    let over = Err(Code::LimitExceeded);

    let follows = |n: usize| {
        let body: String = (0..n)
            .map(|i| format!("follow a through R to b{i}: T\n"))
            .collect();
        format!("find a: T\n{body}show a.x")
    };
    assert_eq!(code(&follows(8)), Ok(()));
    assert_eq!(code(&follows(9)), over);

    let wheres = |n: usize| format!("find a: T\n{}show a.x", "where a.x = 1\n".repeat(n));
    assert_eq!(code(&wheres(32)), Ok(()));
    assert_eq!(code(&wheres(33)), over);

    let fields = |n: usize| format!("find a: T\nshow {}a.x", "a.x, ".repeat(n - 1));
    assert_eq!(code(&fields(64)), Ok(()));
    assert_eq!(code(&fields(65)), over);

    let steps = |n: usize| format!("write\n{}end", "add a: T\n".repeat(n));
    assert_eq!(code(&steps(1000)), Ok(()));
    assert_eq!(code(&steps(1001)), over);

    let depth = |n: usize| {
        format!(
            "find a: T\nwhere {}a.x = 1{}\nshow a.x",
            "(".repeat(n),
            ")".repeat(n)
        )
    };
    assert_eq!(code(&depth(32)), Ok(()));
    assert_eq!(code(&depth(33)), over);

    let name = |n: usize| format!("find a: {}\nshow a.x", "T".repeat(n));
    assert_eq!(code(&name(256)), Ok(()));
    assert_eq!(code(&name(257)), over);

    let take = |n: &str| format!("find a: T\nshow a.x\ntake {n}");
    assert_eq!(code(&take("1000")), Ok(()));
    assert_eq!(code(&take("1001")), over);
    assert_eq!(code(&take("0")), Err(Code::SyntaxError));
    assert_eq!(code(&take("-1")), Err(Code::SyntaxError));

    let document = |n: usize| {
        let query = "find a: T\nshow a.x\n#";
        format!("{query}{}", "x".repeat(n - query.len()))
    };
    assert_eq!(code(&document(65_536)), Ok(()));
    assert_eq!(code(&document(65_537)), over);
}

#[test]
fn the_earlier_error_wins() {
    assert_eq!(refused("find p User\nshow p.x = ?").code, Code::SyntaxError);
}

#[test]
fn positions_count_lines_and_scalar_values() {
    let source = "a\n\"é\" x";
    assert_eq!(position(source, 0), (1, 1));
    assert_eq!(position(source, source.find('x').unwrap()), (2, 5));
}

#[test]
fn a_diagnostic_renders_its_code_and_place() {
    let source = "find p: User\nshow p";
    let text = refused(source).render(source);
    assert!(text.starts_with("MANJO-Q0001 line 2, col 7: "), "{text}");
}

#[test]
fn every_code_is_in_the_registry() {
    let registry: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/errors.json")).unwrap();
    for code in Code::ALL {
        let entry = registry["errors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["code"] == code.code());
        assert_eq!(
            entry.map(|e| &e["name"]),
            Some(&code.name().into()),
            "{code:?}"
        );
    }
}

/// Every corpus query either parses, or fails here with the error and line it records.
#[test]
fn the_corpus_queries_parse_or_fail_as_recorded() {
    let parse_errors: Vec<&str> = Code::ALL.iter().map(|code| code.name()).collect();
    let cases =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/corpus/reference/cases");
    let (mut checked, mut failures) = (0, 0);
    for entry in std::fs::read_dir(&cases).unwrap() {
        let path = entry.unwrap().path();
        if path
            .extension()
            .is_none_or(|extension| extension != "manjoql")
        {
            continue;
        }
        let document = std::fs::read_to_string(&path).unwrap();
        let expected: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path.with_extension("json")).unwrap())
                .unwrap();
        for run in expected["runs"].as_array().unwrap() {
            let source = run["mql"].as_str().unwrap_or(&document);
            let wanted = run["expect"]["error"]
                .as_str()
                .filter(|error| parse_errors.contains(error));
            match (parse(source), wanted) {
                (Ok(_), None) => {}
                (Err(diagnostic), Some(name)) => {
                    assert_eq!(diagnostic.code.name(), name, "{path:?}");
                    let line = position(source, diagnostic.span.start).0;
                    assert_eq!(
                        Some(line as u64),
                        run["expect"]["line"].as_u64(),
                        "{path:?}"
                    );
                    failures += 1;
                }
                (result, wanted) => panic!("{path:?}: wanted {wanted:?}, got {result:?}"),
            }
            checked += 1;
        }
    }
    assert!(
        checked >= 36 && failures >= 6,
        "checked {checked}, failures {failures}"
    );
}

/// Words and marks of the language, joined at random: far more likely to get deep
/// into the parser than random text.
fn token_soup() -> impl Strategy<Value = String> {
    let word = prop::sample::select(vec![
        "find", "where", "follow", "through", "to", "from", "as", "show", "distinct", "take",
        "after", "write", "end", "add", "node", "edge", "by", "connect", "set", "clear", "require",
        "remove", "with", "edges", "and", "or", "not", "is", "missing", "present", "true", "false",
        "a", "T", "_id", ":", ".", ",", "(", ")", "=", "!=", "<", "<=", "-", "[", "]", "$p", "1",
        "\"s\"", "`q`", "\n", "#", "\"", "`", "é",
    ]);
    prop::collection::vec(word, 0..60).prop_map(|words| words.join(" "))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    #[test]
    fn no_input_makes_the_parser_panic(source in prop_oneof![token_soup(), any::<String>()]) {
        if let Err(diagnostic) = parse(&source) {
            // The span is inside the source and on character boundaries.
            prop_assert!(source.get(diagnostic.span.start..diagnostic.span.end).is_some(), "{diagnostic:?}");
            diagnostic.render(&source);
        }
    }
}

#[test]
fn deep_nesting_is_refused_without_recursing_far() {
    let source = format!("find a: T\nwhere {}", "(".repeat(60_000));
    assert_eq!(refused(&source).code, Code::LimitExceeded);
}
