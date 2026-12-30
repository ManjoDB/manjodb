//! The stored bytes, against RFC-0001 §6 and §8.

use manjo_core::{CatalogId, EdgeId, Kind, NodeId, Part, Value};
use manjo_graph::layout::{
    BLOCK, CatalogRecord, Direction, EdgeRecord, Key, LogChange, LogEntry, MigrationRecord,
    NodeRecord, PropertyKey, Receipt, Sort, State, decode_block, encode_block,
};
use manjo_graph::sum::seal;
use proptest::prelude::*;

/// `00 0a` as bytes.
fn hex(text: &str) -> Vec<u8> {
    let bytes = text.split_whitespace();
    bytes.map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
}
fn node(id: u64) -> NodeId {
    NodeId::new(id).unwrap()
}
fn edge(id: u64) -> EdgeId {
    EdgeId::new(id).unwrap()
}
fn catalog(id: u32) -> CatalogId {
    CatalogId::new(id).unwrap()
}
fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}
fn same(key: Key, bytes: &str) {
    assert_eq!(key.encode(), hex(bytes), "{key:?}");
    assert_eq!(Key::decode(&hex(bytes)), Ok(key));
}

#[test]
fn the_examples_of_the_rfc_match() {
    same(Key::Node(node(1)), "03 00 00 00 00 00 00 00 01");
    let george = NodeRecord {
        type_id: catalog(1),
        properties: [
            (PropertyKey::Declared(catalog(4)), Value::Int(30)),
            (PropertyKey::Declared(catalog(3)), text("George")),
        ]
        .into(),
    };
    let bytes = hex("01  00 00 00 01  00 02
         00 00 00 00 03 04 00 00 00 06 47 65 6f 72 67 65
         00 00 00 00 04 02 00 00 00 00 00 00 00 1e");
    assert_eq!(george.encode(), bytes);
    assert_eq!(NodeRecord::decode(&bytes), Ok(george));

    same(Key::Edge(edge(7)), "04 00 00 00 00 00 00 00 07");
    let knows = EdgeRecord {
        type_id: catalog(2),
        from: node(1),
        to: node(2),
        properties: [(PropertyKey::Declared(catalog(5)), Value::Int(2025))].into(),
    };
    let bytes = hex(
        "01 00 00 00 02 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 02
         00 01 00 00 00 00 05 02 00 00 00 00 00 00 07 e9",
    );
    assert_eq!(knows.encode(), bytes);
    assert_eq!(EdgeRecord::decode(&bytes), Ok(knows));

    let open = |at, direction| Key::Block {
        node: node(at),
        direction,
        type_id: catalog(2),
        last: None,
    };
    same(
        open(1, Direction::Out),
        "05 00 00 00 00 00 00 00 01 00 00 00 00 02 ff ff ff ff ff ff ff ff",
    );
    same(
        open(2, Direction::In),
        "05 00 00 00 00 00 00 00 02 01 00 00 00 02 ff ff ff ff ff ff ff ff",
    );
    same(
        Key::Block {
            node: node(1),
            direction: Direction::Out,
            type_id: catalog(2),
            last: Some(edge(7)),
        },
        "05 00 00 00 00 00 00 00 01 00 00 00 00 02 00 00 00 00 00 00 00 07",
    );
    let block = hex("01 00 00 00 00 00 00 00 07 00 00 00 00 00 00 00 02");
    assert_eq!(encode_block(&[(edge(7), node(2))]), block);
    assert_eq!(decode_block(&block), Ok(vec![(edge(7), node(2))]));

    let mut value = Vec::new();
    manjo_core::encode_ordered(&text("George"), &mut value);
    same(
        Key::Index {
            index: catalog(6),
            value,
            node: node(1),
        },
        "07 00 00 00 06 47 65 6f 72 67 65 00 00 00 00 00 00 00 00 00 01",
    );
}

/// The examples added on 2026-12-30.
#[test]
fn the_examples_of_the_amendment_match() {
    let timeline = "01 74 69 6d 65 6c 69 6e 65 5f 69 64";
    same(Key::Meta("timeline_id".to_owned()), timeline);
    let id = "01 3f 9a 0c 5d e1 7b 42 68 8d 01 c2 f4 a6 57 3b e9";
    assert_eq!(
        seal(&hex(timeline), &hex(id)),
        hex(&format!("{id} 30 12 ad dd"))
    );

    let key = Key::Catalog {
        sort: Sort::Index,
        id: catalog(6),
    };
    same(key.clone(), "02 05 00 00 00 06");
    let index = CatalogRecord::Part(Part::Index {
        property: catalog(3),
        unique: true,
    });
    let value = "01 00 00 00 03 01";
    assert_eq!(index.encode(), hex(value));
    assert_eq!(
        seal(&key.encode(), &index.encode()),
        hex(&format!("{value} d4 b7 04 d8"))
    );
    let mut entry = LogEntry {
        request: [0; 16],
        principal: "me".to_owned(),
        time: 0,
        catalog_epoch: 1,
        changes: Vec::new(),
    };
    let header = entry.encode();
    assert_eq!(header.len(), LogEntry::header("me"));
    entry.changes = vec![LogChange {
        key,
        value: Some(index.encode()),
    }];
    let change = hex("05  00 00 00 06 02 05 00 00 00 06  00 00 00 06 01 00 00 00 03 01");
    let bytes = entry.encode();
    assert_eq!(bytes[header.len()..], change);
    assert_eq!(entry.changes[0].size(), change.len());
    assert_eq!(LogEntry::decode(&bytes), Ok(entry));
}

#[test]
fn catalog_objects_follow_the_table() {
    let part = CatalogRecord::Part;
    let cases = [
        (
            Sort::NodeType,
            part(Part::NodeType {
                name: "ab".to_owned(),
                allows_undeclared: true,
            }),
            "01 00 02 61 62 01",
        ),
        (
            Sort::RelationshipType,
            part(Part::RelationshipType {
                name: "R".to_owned(),
                allows_undeclared: false,
            }),
            "01 00 01 52 00 00",
        ),
        (
            Sort::Property,
            part(Part::Property {
                owner: catalog(1),
                name: "p".to_owned(),
                kind: Kind::String,
                optional: true,
            }),
            "01 00 00 00 01 00 01 70 04 01",
        ),
        (
            Sort::Endpoint,
            part(Part::Endpoint {
                relationship: catalog(2),
                from: catalog(1),
                to: catalog(3),
            }),
            "01 00 00 00 02 00 00 00 01 00 00 00 03",
        ),
        (
            Sort::Migration,
            CatalogRecord::Migration(MigrationRecord {
                number: 7,
                checksum: [0xee; 32],
                epoch: 9,
            }),
            "01 00 00 00 07
             ee ee ee ee ee ee ee ee ee ee ee ee ee ee ee ee
             ee ee ee ee ee ee ee ee ee ee ee ee ee ee ee ee
             00 00 00 00 00 00 00 09",
        ),
    ];
    for (sort, record, bytes) in cases {
        assert_eq!(record.sort(), sort);
        assert_eq!(record.encode(), hex(bytes), "{record:?}");
        assert_eq!(CatalogRecord::decode(sort, &hex(bytes)), Ok(record));
    }
    for (sort, bytes) in [
        (Sort::NodeType, "01 00 01 61 02"), // neither yes nor no
        (Sort::RelationshipType, "01 00 01 52 00 01"), // an unknown rule
        (Sort::Property, "01 00 00 00 01 00 01 70 05 01"), // an unknown kind
        (Sort::Property, "01 00 00 00 00 00 01 70 04 01"), // no owner
        (Sort::Index, "01 00 00 00 03 01 00"), // more after the end
        (Sort::Index, "01 00 00 00 03"),    // cut short
    ] {
        assert!(CatalogRecord::decode(sort, &hex(bytes)).is_err(), "{bytes}");
    }
}

#[test]
fn the_other_families_follow_the_table() {
    same(Key::Meta("format".to_owned()), "01 66 6f 72 6d 61 74");
    same(
        Key::Member {
            type_id: catalog(3),
            node: node(9),
        },
        "06 00 00 00 03 00 00 00 00 00 00 00 09",
    );
    same(
        Key::Receipt([0xab; 16]),
        "09 ab ab ab ab ab ab ab ab ab ab ab ab ab ab ab ab",
    );
    same(Key::Log(258), "0a 00 00 00 00 00 00 01 02");
}

#[test]
fn undeclared_properties_come_last_by_name() {
    let record = NodeRecord {
        type_id: catalog(1),
        properties: [
            (PropertyKey::Undeclared("b".to_owned()), Value::Bool(true)),
            (PropertyKey::Declared(catalog(9)), Value::Bool(false)),
            (PropertyKey::Undeclared("a".to_owned()), text("")),
        ]
        .into(),
    };
    let bytes = hex("01 00 00 00 01 00 03  00 00 00 00 09 01 00
         01 00 01 61 04 00 00 00 00  01 00 01 62 01 01");
    assert_eq!(record.encode(), bytes);
    assert_eq!(NodeRecord::decode(&bytes), Ok(record));
}

#[test]
fn receipts_and_log_entries_follow_the_rfc() {
    let receipt = Receipt {
        state: State::Committed,
        fingerprint: [7; 32],
        principal: "me".to_owned(),
        commit_seq: 5,
        time: -1,
        body: vec![1, 2],
    };
    let mut bytes = hex("01 01");
    bytes.extend([7; 32]);
    bytes.extend(hex("00 02 6d 65  00 00 00 00 00 00 00 05"));
    bytes.extend(hex("ff ff ff ff ff ff ff ff  00 00 00 02 01 02"));
    assert_eq!(receipt.encode(), bytes);
    assert_eq!(Receipt::decode(&bytes), Ok(receipt));
    // A fence says nothing about a commit.
    let mut fence = hex("01 02");
    fence.extend([0; 32]);
    fence.extend(hex(
        "00 00  00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 03  00 00 00 00",
    ));
    assert_eq!(Receipt::decode(&fence).unwrap().state, State::Fence);
    fence[10] = 1;
    assert!(Receipt::decode(&fence).is_err());

    let entry = LogEntry {
        request: [9; 16],
        principal: String::new(),
        time: 1,
        catalog_epoch: 2,
        changes: vec![
            LogChange {
                key: Key::Node(node(1)),
                value: None,
            },
            LogChange {
                key: Key::Edge(edge(7)),
                value: Some(vec![0xaa]),
            },
        ],
    };
    let mut bytes = hex("01");
    bytes.extend([9; 16]);
    bytes.extend(hex(
        "00 00  00 00 00 00 00 00 00 01  00 00 00 00 00 00 00 02  00 00 00 02
         02 00 00 00 09 03 00 00 00 00 00 00 00 01
         03 00 00 00 09 04 00 00 00 00 00 00 00 07 00 00 00 01 aa",
    ));
    assert_eq!(entry.encode(), bytes);
    assert_eq!(LogEntry::decode(&bytes), Ok(entry));
}

#[test]
fn bytes_that_no_encoder_writes_are_refused() {
    let refused = [
        "",
        "00",
        "03 00",
        "03 00 00 00 00 00 00 00 00",    // ID 0
        "03 00 10 00 00 00 00 00 00",    // a partition bit
        "03 00 00 00 00 00 00 00 01 00", // more after the end
        "05 00 00 00 00 00 00 00 01 02 00 00 00 02 00 00 00 00 00 00 00 07", // no such direction
        "08 01",
        "02 00 00 00 00 01", // no such sort
        "02 07 00 00 00 01",
        "02 01 00 00 00 00", // ID 0
        "ff",
    ];
    for bytes in refused {
        assert!(Key::decode(&hex(bytes)).is_err(), "{bytes}");
    }
    let blocks = [
        "01",                                                 // empty
        "02 00 00 00 00 00 00 00 07 00 00 00 00 00 00 00 02", // an unknown version
        "01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 02", // edge 0
        "01 00 00 00 00 00 00 00 07 00 00 00 00 00 00 00",    // cut short
    ];
    for bytes in blocks {
        assert!(decode_block(&hex(bytes)).is_err(), "{bytes}");
    }
    let one = &hex(blocks[1])[1..];
    assert!(decode_block(&[&[1], one, one].concat()).is_err(), "twice");
    let many = |count: u64| -> Vec<u8> {
        let ends = (1..=count).flat_map(|id| [id.to_be_bytes(), 1_u64.to_be_bytes()].concat());
        std::iter::once(1).chain(ends).collect()
    };
    assert!(decode_block(&many(BLOCK as u64)).is_ok());
    assert!(decode_block(&many(BLOCK as u64 + 1)).is_err(), "too many");
    let records = [
        "02 00 00 00 01 00 00",    // an unknown version
        "01 00 00 00 00 00 00",    // type 0
        "01 00 00 00 01 00 01",    // a property is missing
        "01 00 00 00 01 00 00 00", // more after the end
        "01 00 00 00 01 00 02 00 00 00 00 04 01 00 00 00 00 00 03 01 00", // out of order
        "01 00 00 00 01 00 02 00 00 00 00 04 01 00 00 00 00 00 04 01 00", // twice
        "01 00 00 00 01 00 02 01 00 01 61 01 00 00 00 00 00 04 01 00", // undeclared first
    ];
    for bytes in records {
        assert!(NodeRecord::decode(&hex(bytes)).is_err(), "{bytes}");
    }
}

/// Whatever a decoder accepts, it would have written the same way.
fn strict<T, E>(bytes: &[u8], decoded: Result<T, E>, encode: impl Fn(&T) -> Vec<u8>) {
    if let Ok(value) = decoded {
        assert_eq!(encode(&value), bytes);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    #[test]
    fn decoders_survive_any_bytes(
        start in prop::sample::select(vec![0_u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]),
        rest in prop::collection::vec(prop_oneof![Just(0_u8), 0..5_u8, any::<u8>()], 0..80),
    ) {
        let mut bytes = vec![start];
        bytes.extend(rest);
        strict(&bytes, Key::decode(&bytes), Key::encode);
        strict(&bytes, NodeRecord::decode(&bytes), NodeRecord::encode);
        strict(&bytes, EdgeRecord::decode(&bytes), EdgeRecord::encode);
        strict(&bytes, Receipt::decode(&bytes), Receipt::encode);
        strict(&bytes, LogEntry::decode(&bytes), LogEntry::encode);
        strict(&bytes, decode_block(&bytes), |ends| encode_block(ends));
        for sort in [
            Sort::NodeType, Sort::RelationshipType, Sort::Property,
            Sort::Endpoint, Sort::Index, Sort::Migration,
        ] {
            strict(&bytes, CatalogRecord::decode(sort, &bytes), CatalogRecord::encode);
        }
    }

    /// A valid record with one byte changed is refused, or is another valid one.
    #[test]
    fn decoders_survive_a_changed_byte(at in 0..36_usize, to in any::<u8>()) {
        let record = EdgeRecord {
            type_id: catalog(2),
            from: node(1),
            to: node(2),
            properties: [(PropertyKey::Declared(catalog(5)), text("abc"))].into(),
        };
        let mut bytes = record.encode();
        let at = at % bytes.len();
        bytes[at] = to;
        strict(&bytes, EdgeRecord::decode(&bytes), EdgeRecord::encode);
    }
}
