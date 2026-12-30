//! The catalog in pieces, one for each stored object (RFC-0001 §6.2).

use std::collections::{BTreeMap, HashMap};

use super::{Catalog, CatalogId, Kind, NodeType, Property, RelationshipType, check_name};

/// One object of the catalog. Its ID is kept beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// A node type.
    NodeType {
        /// Its name.
        name: String,
        /// Whether nodes may hold properties the type does not declare.
        allows_undeclared: bool,
    },
    /// A relationship type.
    RelationshipType {
        /// Its name.
        name: String,
        /// Whether edges may hold properties the type does not declare.
        allows_undeclared: bool,
    },
    /// A declared property.
    Property {
        /// The type it belongs to.
        owner: CatalogId,
        /// Its name.
        name: String,
        /// The kind every value has.
        kind: Kind,
        /// Whether it may be missing.
        optional: bool,
    },
    /// That edges of a type may join two node types.
    Endpoint {
        /// The relationship type.
        relationship: CatalogId,
        /// The source node type.
        from: CatalogId,
        /// The destination node type.
        to: CatalogId,
    },
    /// An index on a property of a node type.
    Index {
        /// The property.
        property: CatalogId,
        /// Whether two nodes may not share a value.
        unique: bool,
    },
}

/// Where the named objects of a catalog are, by ID.
#[derive(Default)]
struct Names {
    nodes: HashMap<CatalogId, String>,
    relationships: HashMap<CatalogId, String>,
    /// Those of node types, with the name of the type.
    properties: HashMap<CatalogId, (String, String)>,
}

/// Every object of a catalog, by ID.
pub type Parts = BTreeMap<CatalogId, Part>;

impl Catalog {
    /// The catalog in pieces.
    pub fn to_parts(&self) -> Parts {
        let mut parts = Parts::new();
        let mut properties = |owner: CatalogId, of: &BTreeMap<String, Property>| {
            let mut found = Parts::new();
            for (name, property) in of {
                let part = Part::Property {
                    owner,
                    name: name.clone(),
                    kind: property.kind,
                    optional: property.optional,
                };
                found.insert(property.id, part);
                if let Some(index) = property.index {
                    let part = Part::Index {
                        property: property.id,
                        unique: property.unique,
                    };
                    found.insert(index, part);
                }
            }
            parts.append(&mut found);
        };
        for node_type in self.node_types.values() {
            properties(node_type.id, &node_type.properties);
        }
        for relationship in self.relationship_types.values() {
            properties(relationship.id, &relationship.properties);
        }
        for (name, node_type) in &self.node_types {
            let part = Part::NodeType {
                name: name.clone(),
                allows_undeclared: node_type.allows_undeclared,
            };
            parts.insert(node_type.id, part);
        }
        for (name, relationship) in &self.relationship_types {
            let part = Part::RelationshipType {
                name: name.clone(),
                allows_undeclared: relationship.allows_undeclared,
            };
            parts.insert(relationship.id, part);
            for (&(from, to), &id) in &relationship.endpoints {
                let part = Part::Endpoint {
                    relationship: relationship.id,
                    from,
                    to,
                };
                parts.insert(id, part);
            }
        }
        parts
    }

    /// Puts a catalog together again. `next_id` is the ID that the next new
    /// object gets.
    ///
    /// # Errors
    ///
    /// What is wrong, once for each object that does not fit.
    pub fn from_parts(parts: &Parts, next_id: u32) -> Result<Self, Vec<String>> {
        let mut problems = Vec::new();
        let mut catalog = Self {
            last_id: next_id.saturating_sub(1),
            ..Self::default()
        };
        if next_id == 0 {
            problems.push("the next catalog ID is 0".to_owned());
        }
        let mut names = Names::default();
        // A part can only refer to parts of an earlier round.
        for round in 0..3 {
            for (&id, part) in parts {
                let place = match part {
                    Part::NodeType { .. } | Part::RelationshipType { .. } => 0,
                    Part::Property { .. } | Part::Endpoint { .. } => 1,
                    Part::Index { .. } => 2,
                };
                if place != round {
                    continue;
                }
                if id.get() >= next_id {
                    let id = id.get();
                    problems.push(format!("catalog object {id} is past the counter {next_id}"));
                }
                if let Err(problem) = catalog.put(&mut names, id, part) {
                    problems.push(format!("catalog object {}: {problem}", id.get()));
                }
            }
        }
        for (name, relationship) in &catalog.relationship_types {
            if relationship.endpoints.is_empty() {
                problems.push(format!("relationship type `{name}` has no endpoint pair"));
            }
        }
        match problems.is_empty() {
            true => Ok(catalog),
            false => Err(problems),
        }
    }

    fn put(&mut self, names: &mut Names, id: CatalogId, part: &Part) -> Result<(), String> {
        let named = |name: &str| check_name(name, "").map_err(|error| error.message);
        let new = |old: bool, name: &str| match old {
            true => Err(format!("the name `{name}` is taken")),
            false => Ok(()),
        };
        match part {
            Part::NodeType {
                name,
                allows_undeclared,
            } => {
                named(name)?;
                new(self.node_types.contains_key(name), name)?;
                let node_type = NodeType {
                    id,
                    allows_undeclared: *allows_undeclared,
                    properties: BTreeMap::new(),
                };
                self.node_types.insert(name.clone(), node_type);
                names.nodes.insert(id, name.clone());
            }
            Part::RelationshipType {
                name,
                allows_undeclared,
            } => {
                named(name)?;
                new(self.relationship_types.contains_key(name), name)?;
                let relationship = RelationshipType {
                    id,
                    allows_undeclared: *allows_undeclared,
                    properties: BTreeMap::new(),
                    endpoints: BTreeMap::new(),
                };
                self.relationship_types.insert(name.clone(), relationship);
                names.relationships.insert(id, name.clone());
            }
            Part::Property {
                owner,
                name,
                kind,
                optional,
            } => {
                named(name)?;
                let node = names.nodes.get(owner);
                let of = match (node, names.relationships.get(owner)) {
                    (Some(t), _) => self.node_types.get_mut(t).map(|t| &mut t.properties),
                    (_, Some(t)) => {
                        let found = self.relationship_types.get_mut(t);
                        found.map(|t| &mut t.properties)
                    }
                    _ => None,
                };
                let of = of.ok_or_else(|| format!("there is no type {}", owner.get()))?;
                new(of.contains_key(name), name)?;
                let property = Property {
                    id,
                    kind: *kind,
                    optional: *optional,
                    unique: false,
                    index: None,
                };
                of.insert(name.clone(), property);
                if let Some(node) = node {
                    names.properties.insert(id, (node.clone(), name.clone()));
                }
            }
            Part::Endpoint {
                relationship,
                from,
                to,
            } => {
                for end in [from, to] {
                    if !names.nodes.contains_key(end) {
                        return Err(format!("there is no node type {}", end.get()));
                    }
                }
                let of = names.relationships.get(relationship);
                let of = of.and_then(|name| self.relationship_types.get_mut(name));
                let missing = || format!("there is no relationship type {}", relationship.get());
                let of = of.ok_or_else(missing)?;
                if of.endpoints.insert((*from, *to), id).is_some() {
                    return Err("it repeats an endpoint pair".to_owned());
                }
            }
            Part::Index { property, unique } => {
                let on = names.properties.get(property).and_then(|(node, name)| {
                    let node = self.node_types.get_mut(node)?;
                    node.properties.get_mut(name)
                });
                let missing = || format!("no node type has a property {}", property.get());
                let on = on.ok_or_else(missing)?;
                if on.index.replace(id).is_some() {
                    return Err("it is a second index on a property".to_owned());
                }
                on.unique = *unique;
            }
        }
        Ok(())
    }

    /// Uses up an ID, for an object that is no part of the schema itself.
    pub fn take_id(&mut self) -> CatalogId {
        self.new_id()
    }

    /// The ID that the next new object gets.
    ///
    /// # Panics
    ///
    /// If every ID is used, which takes four billion schema changes.
    pub fn next_id(&self) -> u32 {
        self.last_id.checked_add(1).expect("there are IDs left")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Change, Target};

    const SCHEMA: &str = r#"{"format": 1,
      "nodeTypes": {
        "User": {"properties": {
          "name": {"kind": "string", "unique": true},
          "age": {"kind": "int", "optional": true, "index": true},
          "score": {"kind": "float"}}},
        "Company": {"undeclared": "allow"}},
      "relationshipTypes": {
        "WORKS_AT": {"undeclared": "allow",
          "endpoints": [{"from": "User", "to": "Company"}, {"from": "Company", "to": "User"}],
          "properties": {"since": {"kind": "boolean", "optional": true}}}}}"#;

    fn catalog() -> Catalog {
        Catalog::from_schema_document(SCHEMA).unwrap()
    }

    fn id(raw: u32) -> CatalogId {
        CatalogId::new(raw).unwrap()
    }

    #[test]
    fn a_catalog_survives_being_taken_apart() {
        for text in [
            SCHEMA,
            r#"{"format": 1}"#,
            include_str!("../../../../spec/corpus/reference/schema.json"),
            include_str!("../../../../spec/corpus/schemas/d1-dependency-impact.json"),
            include_str!("../../../../spec/corpus/schemas/d2-data-lineage.json"),
        ] {
            let catalog = Catalog::from_schema_document(text).unwrap();
            let parts = catalog.to_parts();
            assert_eq!(
                parts.len() as u32 + 1,
                catalog.next_id(),
                "every ID is one part"
            );
            assert_eq!(Catalog::from_parts(&parts, catalog.next_id()), Ok(catalog));
        }
    }

    /// Searching a list for every part would take long here.
    #[test]
    fn a_large_catalog_is_put_together_quickly() {
        let mut parts = Parts::new();
        for node in 0..100_u32 {
            let part = Part::NodeType {
                name: format!("T{node}"),
                allows_undeclared: false,
            };
            parts.insert(id(1 + node), part);
            for n in 0..256 {
                let property = 101 + (node * 256 + n) * 2;
                let part = Part::Property {
                    owner: id(1 + node),
                    name: format!("p{n}"),
                    kind: Kind::Int,
                    optional: true,
                };
                parts.insert(id(property), part);
                let part = Part::Index {
                    property: id(property),
                    unique: false,
                };
                parts.insert(id(property + 1), part);
            }
        }
        let next = 101 + 51_200;
        let catalog = Catalog::from_parts(&parts, next).unwrap();
        assert!(catalog.to_parts() == parts);
    }

    /// The IDs in the examples of RFC-0001 §8.
    #[test]
    fn indexes_and_pairs_get_their_ids_after_properties() {
        let catalog = Catalog::from_schema_document(
            r#"{"format": 1,
              "nodeTypes": {"User": {"properties": {
                "name": {"kind": "string", "unique": true}, "z": {"kind": "int"}}}},
              "relationshipTypes": {"KNOWS": {
                "endpoints": [{"from": "User", "to": "User"}],
                "properties": {"since": {"kind": "int"}}}}}"#,
        );
        let parts = catalog.unwrap().to_parts();
        let index = Part::Index {
            property: id(3),
            unique: true,
        };
        let pair = Part::Endpoint {
            relationship: id(2),
            from: id(1),
            to: id(1),
        };
        assert_eq!((&parts[&id(6)], &parts[&id(7)]), (&index, &pair));
    }

    #[test]
    fn an_index_that_is_made_again_gets_a_new_id() {
        let mut catalog = catalog();
        let on = Target::Node("User".to_owned());
        let index = |catalog: &Catalog| catalog.node_type("User").unwrap().properties["name"].index;
        let (before, next) = (index(&catalog).unwrap(), catalog.next_id());
        let name = "name".to_owned();
        let drop = Change::DropIndex {
            on: on.clone(),
            name: name.clone(),
        };
        catalog.apply(&drop).unwrap();
        assert_eq!(index(&catalog), None);
        assert!(!catalog.to_parts().contains_key(&before));
        let unique = false;
        catalog
            .apply(&Change::CreateIndex { on, name, unique })
            .unwrap();
        assert_eq!(index(&catalog), Some(id(next)));
        assert_eq!(catalog.next_id(), next + 1);
    }

    #[test]
    fn a_catalog_with_a_part_too_few_or_too_many_is_refused() {
        let catalog = catalog();
        let (parts, next) = (catalog.to_parts(), catalog.next_id());
        let refused = |parts: &Parts, next: u32| {
            let problems = Catalog::from_parts(parts, next).unwrap_err();
            assert!(!problems.is_empty());
            problems.join("; ")
        };
        // Without a type, what belongs to it hangs in the air.
        for (&id, part) in &parts {
            let mut fewer = parts.clone();
            fewer.remove(&id);
            let needed = match part {
                Part::NodeType { .. } | Part::RelationshipType { .. } => true,
                Part::Property { name, .. } => name == "name" || name == "age",
                Part::Endpoint { .. } | Part::Index { .. } => false,
            };
            assert_eq!(
                Catalog::from_parts(&fewer, next).is_err(),
                needed,
                "{part:?}"
            );
        }
        let with = |part: Part| {
            let mut more = parts.clone();
            more.insert(id(next), part);
            refused(&more, next + 1)
        };
        let node = |name: &str| Part::NodeType {
            name: name.to_owned(),
            allows_undeclared: false,
        };
        assert!(with(node("User")).contains("taken"));
        assert!(with(node("_hidden")).contains("start"));
        assert!(with(node("")).contains("bytes"));
        let user = catalog.node_type("User").unwrap();
        let works = catalog.relationship_type("WORKS_AT").unwrap();
        let company = catalog.node_type("Company").unwrap().id;
        let index = |property| Part::Index {
            property,
            unique: false,
        };
        assert!(with(index(user.properties["name"].id)).contains("second"));
        assert!(with(index(works.properties["since"].id)).contains("no node type"));
        let pair = |from, to| Part::Endpoint {
            relationship: works.id,
            from,
            to,
        };
        assert!(with(pair(user.id, company)).contains("repeats"));
        assert!(with(pair(user.id, works.id)).contains("no node type"));
        let lonely = Part::RelationshipType {
            name: "LIKES".to_owned(),
            allows_undeclared: false,
        };
        assert!(with(lonely).contains("no endpoint pair"));
        assert!(refused(&parts, next - 1).contains("past the counter"));
    }
}
