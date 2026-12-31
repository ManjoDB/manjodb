//! The binder: names, types, output keys, parameters, and signatures.

use std::collections::BTreeMap;

use manjo_core::{Catalog, Float, NodeId, Value};
use manjo_mql::ir::{Bound, Constant, Op, Property, Statement, Term, Ty, WriteOp};
use manjo_mql::{Code, Diagnostic, compile, conditions, position};
use serde_json::{Value as Json, json};

fn fixture() -> Catalog {
    Catalog::from_schema_document(include_str!("../../../spec/corpus/reference/schema.json"))
        .unwrap()
}
/// Kinds the fixture lacks, and a type that allows undeclared properties.
fn kinds() -> Catalog {
    Catalog::from_schema_document(
        &json!({"format": 1,
            "nodeTypes": {
                "T": {"properties": {
                    "b": {"kind": "boolean"}, "i": {"kind": "int"}, "f": {"kind": "float"},
                    "s": {"kind": "string", "unique": true}, "odd name": {"kind": "int"},
                    "id": {"kind": "int", "optional": true}
                }},
                "Open": {"undeclared": "allow"}
            },
            "relationshipTypes": {"R": {"endpoints": [{"from": "T", "to": "T"}, {"from": "Open", "to": "T"}]}}
        })
        .to_string(),
    )
    .unwrap()
}

fn bound(catalog: &Catalog, source: &str) -> Bound {
    compile(source, catalog).unwrap_or_else(|d| panic!("{}", d.render(source)))
}
fn refused(catalog: &Catalog, source: &str) -> Diagnostic {
    match compile(source, catalog) {
        Err(diagnostic) => diagnostic,
        Ok(bound) => panic!("{source:?} should be refused: {bound:?}"),
    }
}
/// The code and the source text under the span, against the `kinds` schema.
#[track_caller]
fn fault(source: &str, code: Code, text: &str) -> Diagnostic {
    let diagnostic = refused(&kinds(), source);
    assert_eq!(diagnostic.code, code, "{}", diagnostic.render(source));
    assert_eq!(
        &source[diagnostic.span.start..diagnostic.span.end],
        text,
        "{}",
        diagnostic.render(source)
    );
    diagnostic
}
/// `find t: T`, a `where`, and a `show`.
fn filtered(predicate: &str) -> String {
    format!("find t: T\nwhere {predicate}\nshow t.i")
}
fn params(given: &[(&str, Option<Value>)]) -> BTreeMap<String, Option<Value>> {
    given
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect()
}
fn text(s: &str) -> Option<Value> {
    Some(Value::String(s.into()))
}

#[test]
fn a_read_binds_names_to_slots_and_types_to_ids() {
    let catalog = fixture();
    let plan = bound(
        &catalog,
        "find p: User\nwhere p.age > 1\nfollow p through WORKS_AT to c: Company\nshow p.name, c._id",
    );
    let names: Vec<_> = plan.variables.iter().map(|v| v.name.as_deref()).collect();
    assert_eq!(
        names,
        [Some("p"), None, Some("c")],
        "the anonymous edge has a slot of its own"
    );
    assert_eq!(
        plan.variables[0].type_id,
        catalog.node_type("User").unwrap().id
    );
    assert_eq!(
        plan.variables[1].type_id,
        catalog.relationship_type("WORKS_AT").unwrap().id
    );
    let Statement::Read(read) = &plan.statement else {
        panic!()
    };
    assert!(matches!(
        read.ops[..],
        [
            Op::Filter { .. },
            Op::Expand {
                from: 0,
                edge: 1,
                to: 2,
                ..
            }
        ]
    ));
    assert_eq!(read.limit, 100);
    assert!(read.after.is_none() && !read.distinct);
}

#[test]
fn a_write_binds_every_step_and_converts_what_it_can() {
    let plan = bound(
        &kinds(),
        "write\nadd a: T\nnode b: T by s = \"k\"\nnode c: T by _id = \"7\"\n\
         connect a through e: R to b\nset a.f = 2\nremove edge e\nremove node c with edges\nshow a._id\nend",
    );
    let Statement::Write(write) = &plan.statement else {
        panic!()
    };
    let ops: Vec<_> = write.steps.iter().map(|step| &step.op).collect();
    assert!(matches!(ops[0], WriteOp::Add { slot: 0 }));
    assert!(
        matches!(ops[1], WriteOp::Match { by: Property::Stored { name, .. }, .. } if name == "s")
    );
    let seven = Term::Constant(Constant::Node(NodeId::new(7).unwrap()));
    assert!(matches!(ops[2], WriteOp::Match { by: Property::Id, value, .. } if *value == seven));
    let two = Term::Constant(Constant::Value(Value::Float(Float::new(2.0).unwrap())));
    assert!(
        matches!(ops[4], WriteOp::Set(set) if set[0].1 == two),
        "an Int becomes the Float it equals"
    );
    assert!(matches!(ops[5], WriteOp::RemoveEdge { .. }));
    assert!(matches!(
        ops[6],
        WriteOp::RemoveNode {
            with_edges: true,
            ..
        }
    ));
    assert_eq!(write.columns.len(), 1);
}

#[test]
fn names_must_be_bound_once_and_before_use() {
    let d = fault("find a: T\nshow b.i", Code::UnboundName, "b");
    assert!(d.message.contains("`a`"), "{}", d.message);
    let d = fault("find person: T\nshow persn.i", Code::UnboundName, "persn");
    assert!(d.message.contains("did you mean `person`"), "{}", d.message);
    let d = fault(
        "find a: T\nfollow a through R to a: T\nshow a.i",
        Code::DuplicateBinding,
        "a",
    );
    assert_eq!(d.related.len(), 1);
    fault(
        "find a: T\nwhere b.i = 1\nfollow a through R to b: T\nshow a.i",
        Code::UnboundName,
        "b",
    );
}

#[test]
fn a_node_step_needs_a_node() {
    let d = fault(
        "find a: T\nfollow a through e: R to b: T\nfollow e through R to c: T\nshow a.i",
        Code::WrongBindingKind,
        "e",
    );
    assert!(
        d.message.contains("starts from a node") && d.message.contains("line 2"),
        "{}",
        d.message
    );
    fault(
        "write\nadd a: T\nconnect a through e: R to a\nremove node e\nend",
        Code::WrongBindingKind,
        "e",
    );
    fault(
        "write\nadd a: T\nremove edge a\nend",
        Code::WrongBindingKind,
        "a",
    );
}

#[test]
fn types_and_properties_must_be_declared() {
    let d = fault("find a: Nope\nshow a.i", Code::UnknownType, "Nope");
    assert!(d.message.contains("node type"), "{}", d.message);
    fault("find a: R\nshow a.i", Code::UnknownType, "R");
    fault(
        "find a: T\nfollow a through T to b: T\nshow a.i",
        Code::UnknownType,
        "T",
    );
    fault("find a: T\nshow a.nope", Code::UnknownProperty, "nope");
    fault("find a: T\nshow a._from", Code::UnknownProperty, "_from");
    fault("find a: Open\nshow a._nope", Code::UnknownProperty, "_nope");
    fault("find a: T\nshow a.I", Code::UnknownProperty, "I");
    bound(&kinds(), "find a: Open\nshow a.anything");
    bound(
        &kinds(),
        "find a: T\nfollow a through e: R to b: T\nshow e._from, e._to, e._type, e._id",
    );
}

#[test]
fn an_endpoint_error_lists_the_pairs_and_the_corrected_clause() {
    let source =
        "find company: Company\nfollow company through WORKS_AT to person: User\nshow person.name";
    let diagnostic = refused(&fixture(), source);
    assert_eq!(diagnostic.code, Code::EndpointNotAllowed);
    for part in [
        "User → Company",
        "follow company through WORKS_AT from person: User",
    ] {
        assert!(diagnostic.message.contains(part), "{}", diagnostic.message);
    }
    fault(
        "write\nadd a: T\nadd o: Open\nconnect a through e: R to o\nend",
        Code::EndpointNotAllowed,
        "R",
    );
}

#[test]
fn comparisons_follow_the_table_of_the_plan() {
    for allowed in [
        "t.i = t.f",
        "t.i < 1.5",
        "t.f = 1",
        "t.s > \"a\"",
        "t.b = true",
        "t.b != t.b",
        "t._id = \"3\"",
        "t._id > t._id",
    ] {
        bound(&kinds(), &filtered(allowed));
    }
    for (rejected, at) in [
        ("t.i = \"1\"", "t.i = \"1\""),
        ("t.s = 1", "t.s = 1"),
        ("t.b < true", "t.b < true"),
        ("t.b > t.b", "t.b > t.b"),
        ("t._id = 3", "t._id = 3"),
        ("t._id = t.i", "t._id = t.i"),
        ("t._type = 1", "t._type = 1"),
    ] {
        fault(&filtered(rejected), Code::TypeMismatch, at);
    }
    fault(&filtered("t._id = \"03\""), Code::InvalidId, "\"03\"");
    // Kinds that show only at run time are allowed, but never an order of Booleans.
    bound(
        &kinds(),
        "find o: Open\nwhere o.x = 1 and o.x = o.y\nshow o.x",
    );
    let ordered_boolean = "find o: Open\nwhere o.x < true\nshow o.x";
    assert_eq!(refused(&kinds(), ordered_boolean).code, Code::TypeMismatch);
    // An edge ID and a node ID never compare.
    fault(
        "find a: T\nfollow a through e: R to b: T\nwhere e._id = a._id\nshow a.i",
        Code::TypeMismatch,
        "e._id = a._id",
    );
}

#[test]
fn assignments_are_checked() {
    let step = |body: &str| format!("write\nadd t: T\n{body}\nend");
    fault(&step("set t.i = 1.0"), Code::TypeMismatch, "1.0");
    fault(
        &step("set t.f = 9007199254740993"),
        Code::TypeMismatch,
        "9007199254740993",
    );
    fault(&step("set t.s = true"), Code::TypeMismatch, "true");
    fault(&step("set t._id = \"1\""), Code::MetadataReadOnly, "_id");
    fault(&step("clear t._type"), Code::MetadataReadOnly, "_type");
    fault(
        &step("set t.i = 1, t.i = 2"),
        Code::DuplicateAssignment,
        "i",
    );
    fault(&step("clear t.i, t.i"), Code::DuplicateAssignment, "i");
    bound(&kinds(), &step("set t.i = 1\nset t.i = 2"));
}

#[test]
fn by_needs_the_id_or_a_unique_property() {
    fault(
        "write\nnode t: T by i = 1\nend",
        Code::PropertyNotUnique,
        "i",
    );
    fault(
        "write\nnode t: T by _type = \"T\"\nend",
        Code::PropertyNotUnique,
        "_type",
    );
    fault(
        "write\nedge e: R by nope = 1\nend",
        Code::UnknownProperty,
        "nope",
    );
}

#[test]
fn a_removed_alias_cannot_be_used_again() {
    let d = fault(
        "write\nadd t: T\nremove node t\nset t.i = 1\nend",
        Code::RemovedAlias,
        "t",
    );
    assert_eq!(d.related.len(), 1);
    fault(
        "write\nadd t: T\nremove node t\nshow t._id\nend",
        Code::RemovedAlias,
        "t",
    );
    fault(
        "write\nadd t: T\nremove node t\nremove node t\nend",
        Code::RemovedAlias,
        "t",
    );
}

#[test]
fn output_keys_are_unique_identifiers() {
    let columns = |source: &str| -> Vec<String> {
        let signature = bound(&kinds(), source).signature();
        signature["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        columns("find t: T\nshow t._id, t.i, t._type as kind"),
        ["t_id", "t_i", "kind"]
    );
    let d = fault(
        "find t: T\nshow t._id, t.id",
        Code::DuplicateOutputKey,
        "t.id",
    );
    assert!(
        d.message.contains("t._id") && d.message.contains("`as`"),
        "{}",
        d.message
    );
    fault(
        "find t: T\nshow t.i as x, t.f as x",
        Code::DuplicateOutputKey,
        "x",
    );
    fault(
        "find t: T\nshow t.`odd name`",
        Code::KeyNeedsName,
        "t.`odd name`",
    );
    assert_eq!(columns("find t: T\nshow t.`odd name` as odd"), ["odd"]);
}

#[test]
fn a_signature_states_parameters_and_columns() {
    let catalog = Catalog::from_schema_document(include_str!(
        "../../../spec/corpus/schemas/d1-dependency-impact.json"
    ))
    .unwrap();
    let plan = bound(
        &catalog,
        "find dependency: Service\nwhere dependency.key = $service_key\n\
         follow dependency through link: DEPENDS_ON from consumer: Service\n\
         show consumer._id, consumer.name, consumer.tier, link.observed_at_ms\ntake 50 after $cursor",
    );
    assert_eq!(
        plan.signature(),
        json!({
            "profile": "mql.v0_1",
            "statement": "read",
            "parameters": [{"name": "service_key", "kind": "string"}, {"name": "cursor", "kind": "string"}],
            "columns": [
                {"name": "consumer_id", "kind": "node_id", "may_be_missing": false},
                {"name": "consumer_name", "kind": "string", "may_be_missing": false},
                {"name": "consumer_tier", "kind": "int", "may_be_missing": true},
                {"name": "link_observed_at_ms", "kind": "int", "may_be_missing": false},
            ],
        })
    );
    let open = bound(&kinds(), "write\nadd o: Open\nset o.x = $v\nshow o.x\nend").signature();
    assert_eq!(open["statement"], "write");
    assert_eq!(
        open["parameters"],
        json!([{"name": "v", "kind": "unknown"}])
    );
    assert_eq!(
        open["columns"],
        json!([{"name": "o_x", "kind": "unknown", "may_be_missing": true}])
    );
}

#[test]
fn a_parameter_has_one_kind_from_its_uses() {
    let d = fault(
        &filtered("t.i = $x and t.s = $x"),
        Code::ParameterKind,
        "$x",
    );
    assert_eq!(d.related.len(), 1);
    fault(
        "find t: T\nwhere t.i = $x\nshow t.i\ntake 1 after $x",
        Code::ParameterKind,
        "$x",
    );
    // A binding error later in the document still comes first.
    fault(
        "find t: T\nwhere t.i = $x and t.s = $x\nshow u.i",
        Code::UnboundName,
        "u",
    );
    // An undeclared use adds no kind.
    let plan = bound(
        &kinds(),
        "find o: Open\nfollow o through R to t: T\nwhere o.x = $v and t.i = $v\nshow t.i",
    );
    assert_eq!(plan.parameters[0].ty, Ty::Int);
}

#[test]
fn arguments_are_checked_against_the_kinds() {
    let plan = bound(
        &kinds(),
        "find t: T\nwhere t.f = $f and t._id = $id and t.i = $i\nshow t.i",
    );
    let good = [
        ("f", Some(Value::Int(2))),
        ("id", text("5")),
        ("i", Some(Value::Int(3))),
    ];
    assert_eq!(
        plan.arguments(&params(&good)).unwrap(),
        [
            Constant::Value(Value::Float(Float::new(2.0).unwrap())),
            Constant::Node(NodeId::new(5).unwrap()),
            Constant::Value(Value::Int(3)),
        ]
    );
    let code = |name: &str, value: Option<Value>| {
        let mut given = params(&good);
        given.insert(name.to_owned(), value);
        plan.arguments(&given).unwrap_err().code
    };
    assert_eq!(code("i", None), Code::NullParameter);
    assert_eq!(
        code("i", Some(Value::Float(Float::new(1.0).unwrap()))),
        Code::ParameterKind
    );
    assert_eq!(
        code("f", Some(Value::Int(9_007_199_254_740_993))),
        Code::ParameterKind
    );
    assert_eq!(code("id", Some(Value::Int(5))), Code::ParameterKind);
    assert_eq!(code("id", text("0")), Code::InvalidId);
    assert_eq!(code("extra", text("x")), Code::UnusedParameter);
    let missing = params(&good[..2]);
    assert_eq!(
        plan.arguments(&missing).unwrap_err().code,
        Code::MissingParameter
    );
}

#[test]
fn an_undeclared_parameter_keeps_the_kind_sent() {
    let plan = bound(&kinds(), "find o: Open\nwhere o.x = $v\nshow o.x");
    let arguments = plan
        .arguments(&params(&[("v", Some(Value::Bool(true)))]))
        .unwrap();
    assert_eq!(arguments, [Constant::Value(Value::Bool(true))]);
}

#[test]
fn parameters_are_limited() {
    let predicate: Vec<String> = (0..257).map(|i| format!("t.i = $p{i}")).collect();
    let source = filtered(&predicate.join(" and "));
    assert_eq!(refused(&kinds(), &source).code, Code::LimitExceeded);

    let plan = bound(&kinds(), &filtered("t.s = $s"));
    let big = "x".repeat((1 << 20) + 1);
    let error = plan
        .arguments(&params(&[("s", Some(Value::String(big)))]))
        .unwrap_err();
    assert_eq!(error.code, Code::LimitExceeded);
}

/// Every static or parameter error in the corpus, with its line. Runs that fail
/// only when executed must pass here.
#[test]
fn the_corpus_binds_or_fails_as_recorded() {
    let catalog = fixture();
    let ours: Vec<&str> = Code::ALL
        .iter()
        .filter(|code| code.is_static())
        .map(|code| code.name())
        .collect();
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
        let expected: Json =
            serde_json::from_str(&std::fs::read_to_string(path.with_extension("json")).unwrap())
                .unwrap();
        for run in expected["runs"].as_array().unwrap() {
            // A run that only changes data between other runs.
            let Some(expect) = run.get("expect") else {
                continue;
            };
            let source = run["mql"].as_str().unwrap_or(&document);
            let wanted = expect["error"]
                .as_str()
                .filter(|error| ours.contains(error));
            let given: BTreeMap<String, Option<Value>> = run["params"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, value)| (name.clone(), wire(value)))
                .collect();
            let result = compile(source, &catalog).and_then(|plan| plan.arguments(&given));
            match (result, wanted) {
                (Ok(_), None) => {}
                (Err(diagnostic), Some(name)) => {
                    assert_eq!(
                        diagnostic.code.name(),
                        name,
                        "{path:?}: {}",
                        diagnostic.render(source)
                    );
                    if let Some(line) = expect["line"].as_u64() {
                        assert_eq!(
                            position(source, diagnostic.span.start).0 as u64,
                            line,
                            "{path:?}"
                        );
                    }
                    failures += 1;
                }
                (result, wanted) => panic!("{path:?}: wanted {wanted:?}, got {result:?}"),
            }
            checked += 1;
        }
    }
    assert!(
        checked >= 36 && failures >= 11,
        "checked {checked}, failures {failures}"
    );
}

/// The wire values the corpus uses (RFC-0005 §2). A cursor is any string here.
fn wire(value: &Json) -> Option<Value> {
    match value {
        Json::Null => None,
        Json::Bool(b) => Some(Value::Bool(*b)),
        Json::Number(n) => Some(Value::Int(n.as_i64().unwrap())),
        Json::String(s) => Some(Value::String(s.clone())),
        Json::Object(o) if o.contains_key("$float") => {
            Float::new(o["$float"].as_str().unwrap().parse().unwrap()).map(Value::Float)
        }
        _ => Some(Value::String("cursor".into())),
    }
}

/// Conditions on the edges of a path (RFC-0010).
#[test]
fn conditions_share_their_parameters() {
    let catalog = kinds();
    let made = conditions(
        &[("e._from = $n", "R"), ("e._to = $n and e._id != $e", "R")],
        &catalog,
    );
    let made = made.unwrap();
    assert_eq!(made.all.len(), 2);
    assert_eq!(made.all[1].edge.type_name, "R");
    let kinds: Vec<_> = made.parameters.iter().map(|p| (&*p.name, p.ty)).collect();
    assert_eq!(kinds, [("n", Ty::NodeId), ("e", Ty::EdgeId)]);
    let id = |text: &str| Some(Value::String(text.to_owned()));
    let given = params(&[("n", id("7")), ("e", id("8"))]);
    assert_eq!(made.arguments(&given).unwrap().len(), 2);
    let error = made.arguments(&params(&[("n", id("7"))])).unwrap_err();
    assert_eq!(error.code, Code::MissingParameter);
}

#[test]
fn a_mistake_names_its_condition() {
    let catalog = kinds();
    let wrong = |second: &str| {
        let (at, error) = conditions(&[("e._id = $x", "R"), (second, "R")], &catalog).unwrap_err();
        assert_eq!(at, 1, "{second}");
        error.code
    };
    assert_eq!(wrong("e.nothing = 1"), Code::UnknownProperty);
    assert_eq!(wrong("a._id = \"1\""), Code::UnboundName);
    assert_eq!(wrong("e._to = $x"), Code::ParameterKind);
    assert_eq!(wrong("e._id = \"1\" take 5"), Code::SyntaxError);
    assert_eq!(wrong("where e._id = \"1\""), Code::SyntaxError);
    assert_eq!(wrong(""), Code::SyntaxError);
    assert_eq!(wrong(&"x".repeat(70_000)), Code::LimitExceeded);

    // The likeliest one is to leave out the edge.
    let (_, error) = conditions(&[("environment = 1", "R")], &catalog).unwrap_err();
    assert!(
        error.message.contains("`e.environment"),
        "{}",
        error.message
    );
}
