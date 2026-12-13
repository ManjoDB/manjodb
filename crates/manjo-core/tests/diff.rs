//! Schema diff (RFC-0003 §4.4).

use manjo_core::{Catalog, CatalogCode, Migration, migration_file};
use serde_json::{Value as Json, json};

fn catalog(node_types: Json, relationship_types: Json) -> Catalog {
    let document = json!({
        "format": 1, "nodeTypes": node_types, "relationshipTypes": relationship_types
    });
    Catalog::from_schema_document(&document.to_string()).unwrap()
}

/// The steps as the migration file writes them.
fn steps(current: &Catalog, desired: &Catalog) -> Vec<Json> {
    let changes = current.diff(desired).unwrap();
    changes.iter().map(manjo_core::Change::to_json).collect()
}

/// Applying the diff leaves a catalog that differs in nothing.
fn reaches(current: &Catalog, desired: &Catalog) {
    let mut result = current.clone();
    for change in current.diff(desired).unwrap() {
        result
            .apply(&change)
            .unwrap_or_else(|e| panic!("{change:?}: {e}"));
    }
    result.check_complete().unwrap();
    assert_eq!(steps(&result, desired), Vec::<Json>::new());
}

fn old() -> Catalog {
    catalog(
        json!({
            "Gone": {"properties": {"x": {"kind": "int"}}},
            "User": {"properties": {
                "name": {"kind": "string", "index": true},
                "nick": {"kind": "string", "optional": true},
                "age": {"kind": "int"}
            }}
        }),
        json!({
            "KNOWS": {"endpoints": [{"from": "User", "to": "User"}, {"from": "User", "to": "Gone"}]},
            "OLD": {"endpoints": [{"from": "User", "to": "User"}]}
        }),
    )
}
fn new() -> Catalog {
    catalog(
        json!({
            "Team": {"undeclared": "allow", "properties": {"key": {"kind": "string", "unique": true}}},
            "User": {"properties": {
                "name": {"kind": "string", "unique": true},
                "nick": {"kind": "string"},
                "age": {"kind": "int", "optional": true}
            }}
        }),
        json!({
            "KNOWS": {"endpoints": [{"from": "User", "to": "User"}, {"from": "User", "to": "Team"}]},
            "IN": {"endpoints": [{"from": "User", "to": "Team"}]}
        }),
    )
}

#[test]
fn equivalent_catalogs_need_no_steps() {
    assert_eq!(steps(&old(), &old()), Vec::<Json>::new());
}

#[test]
fn steps_come_in_the_order_of_the_rfc() {
    let team = json!({"node": "Team"});
    let user = json!({"node": "User"});
    assert_eq!(
        steps(&old(), &new()),
        [
            json!({"op": "create_node_type", "type": "Team", "undeclared": "allow"}),
            json!({"op": "create_relationship_type", "type": "IN",
                   "endpoints": [{"from": "User", "to": "Team"}]}),
            json!({"op": "add_endpoint", "type": "KNOWS", "from": "User", "to": "Team"}),
            json!({"op": "add_property", "on": team, "name": "key", "kind": "string"}),
            json!({"op": "relax_property", "on": user, "name": "age"}),
            json!({"op": "drop_index", "on": user, "name": "name"}),
            json!({"op": "remove_endpoint", "type": "KNOWS", "from": "User", "to": "Gone"}),
            json!({"op": "drop_relationship_type", "type": "OLD"}),
            json!({"op": "drop_node_type", "type": "Gone"}),
            json!({"op": "create_index", "on": team, "name": "key", "unique": true}),
            json!({"op": "create_index", "on": user, "name": "name", "unique": true}),
            json!({"op": "require_property", "on": user, "name": "nick"}),
        ]
    );
    reaches(&old(), &new());
    reaches(&new(), &old());
}

#[test]
fn a_diff_from_nothing_builds_each_reference_schema() {
    let documents = [
        include_str!("../../../spec/corpus/reference/schema.json"),
        include_str!("../../../spec/corpus/schemas/d1-dependency-impact.json"),
        include_str!("../../../spec/corpus/schemas/d2-data-lineage.json"),
    ];
    for document in documents {
        let desired = Catalog::from_schema_document(document).unwrap();
        reaches(&Catalog::default(), &desired);
        reaches(&desired, &Catalog::default());
    }
}

#[test]
fn a_change_of_kind_is_not_supported() {
    let with = |kind: &str| {
        catalog(
            json!({"User": {"properties": {"age": {"kind": kind}}}}),
            json!({}),
        )
    };
    let error = with("int").diff(&with("string")).unwrap_err();
    assert_eq!(error.code, CatalogCode::UnsupportedChange);
    assert!(error.message.contains("User.age"), "{}", error.message);
}

#[test]
fn a_rename_is_never_inferred_but_is_pointed_out() {
    let with = |name: &str| {
        catalog(
            json!({"User": {"properties": {name: {"kind": "int", "optional": true}}}}),
            json!({}),
        )
    };
    let changes = with("age").diff(&with("years")).unwrap();
    assert_eq!(changes.len(), 2);
    let hints = manjo_core::rename_hints(&with("age"), &changes);
    assert_eq!(hints.len(), 1);
    assert!(
        hints[0].contains("age") && hints[0].contains("years"),
        "{}",
        hints[0]
    );
}

#[test]
fn a_generated_file_reads_back_as_the_same_steps() {
    let changes = old().diff(&new()).unwrap();
    let file = migration_file(3, "to_new", 7, &changes).to_string();
    let parsed = Migration::parse(&file).unwrap();
    assert_eq!((parsed.number, parsed.expected_epoch), (3, 7));
    let read: Vec<_> = parsed.steps.into_iter().map(|step| step.change).collect();
    assert_eq!(read, changes);
}
