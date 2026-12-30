//! The steps that turn one catalog into another (RFC-0003 §4.4).

use std::collections::{BTreeMap, BTreeSet};

use super::{Catalog, Kind, Property, RelationshipType};
use crate::{CatalogCode, CatalogError, Change, Target};

/// The steps by group, in the order the groups apply.
#[derive(Default)]
struct Groups {
    create_nodes: Vec<Change>,
    create_relationships: Vec<Change>,
    add_endpoints: Vec<Change>,
    loosen: Vec<Change>,
    drop_indexes: Vec<Change>,
    remove_endpoints: Vec<Change>,
    drop_relationships: Vec<Change>,
    drop_properties: Vec<Change>,
    drop_nodes: Vec<Change>,
    tighten: Vec<Change>,
}

/// What a type of either sort has.
struct Parts<'a> {
    allows_undeclared: bool,
    properties: &'a BTreeMap<String, Property>,
}

impl Catalog {
    fn pairs(&self, of: &RelationshipType) -> BTreeSet<(String, String)> {
        let name = |id| self.node_type_name(id).unwrap_or_default().to_owned();
        of.endpoints().map(|(a, b)| (name(a), name(b))).collect()
    }

    /// The steps that make this catalog equivalent to `desired`. Equivalent
    /// catalogs need none. A rename is never inferred: it is a drop and an add.
    ///
    /// The steps a new type's properties and indexes need are listed, because
    /// the steps that create a type carry neither.
    ///
    /// # Errors
    ///
    /// `unsupported_change` for a property whose kind differs.
    pub fn diff(&self, desired: &Self) -> Result<Vec<Change>, CatalogError> {
        let mut groups = Groups::default();

        for (name, wanted) in &desired.node_types {
            let parts = Parts {
                allows_undeclared: wanted.allows_undeclared,
                properties: &wanted.properties,
            };
            let on = Target::Node(name.clone());
            match self.node_types.get(name) {
                Some(found) => {
                    let found = Parts {
                        allows_undeclared: found.allows_undeclared,
                        properties: &found.properties,
                    };
                    groups.compare(&on, &found, &parts)?;
                }
                None => {
                    groups.create_nodes.push(Change::CreateNodeType {
                        name: name.clone(),
                        allows_undeclared: parts.allows_undeclared,
                    });
                    groups.fill(&on, parts.properties);
                }
            }
        }
        for (name, wanted) in &desired.relationship_types {
            let parts = Parts {
                allows_undeclared: wanted.allows_undeclared,
                properties: &wanted.properties,
            };
            let on = Target::Relationship(name.clone());
            let pairs = desired.pairs(wanted);
            let Some(found) = self.relationship_types.get(name) else {
                groups
                    .create_relationships
                    .push(Change::CreateRelationshipType {
                        name: name.clone(),
                        allows_undeclared: parts.allows_undeclared,
                        endpoints: pairs.into_iter().collect(),
                    });
                groups.fill(&on, parts.properties);
                continue;
            };
            let old = self.pairs(found);
            for (from, to) in pairs.difference(&old) {
                groups.add_endpoints.push(Change::AddEndpoint {
                    name: name.clone(),
                    from: from.clone(),
                    to: to.clone(),
                });
            }
            for (from, to) in old.difference(&pairs) {
                groups.remove_endpoints.push(Change::RemoveEndpoint {
                    name: name.clone(),
                    from: from.clone(),
                    to: to.clone(),
                });
            }
            let found = Parts {
                allows_undeclared: found.allows_undeclared,
                properties: &found.properties,
            };
            groups.compare(&on, &found, &parts)?;
        }
        for name in self.relationship_types.keys() {
            if !desired.relationship_types.contains_key(name) {
                let on = Target::Relationship(name.clone());
                groups.drop_relationships.push(Change::DropType(on));
            }
        }
        for name in self.node_types.keys() {
            if !desired.node_types.contains_key(name) {
                let on = Target::Node(name.clone());
                groups.drop_nodes.push(Change::DropType(on));
            }
        }

        Ok([
            groups.create_nodes,
            groups.create_relationships,
            groups.add_endpoints,
            groups.loosen,
            groups.drop_indexes,
            groups.remove_endpoints,
            groups.drop_relationships,
            groups.drop_properties,
            groups.drop_nodes,
            groups.tighten,
        ]
        .concat())
    }
}

impl Groups {
    fn add(&mut self, on: &Target, name: &str, property: &Property) {
        self.loosen.push(Change::AddProperty {
            on: on.clone(),
            name: name.to_owned(),
            kind: property.kind,
            optional: property.optional,
        });
    }

    fn index(&mut self, on: &Target, name: &str, property: &Property) {
        if property.index.is_some() {
            self.tighten.push(Change::CreateIndex {
                on: on.clone(),
                name: name.to_owned(),
                unique: property.unique,
            });
        }
    }

    /// The properties and indexes of a type that is being created.
    fn fill(&mut self, on: &Target, properties: &BTreeMap<String, Property>) {
        for (name, property) in properties {
            self.add(on, name, property);
            self.index(on, name, property);
        }
    }

    /// The changes to a type both catalogs have.
    fn compare(&mut self, on: &Target, old: &Parts, new: &Parts) -> Result<(), CatalogError> {
        let undeclared = |allow| Change::SetUndeclared {
            on: on.clone(),
            allow,
        };
        match (old.allows_undeclared, new.allows_undeclared) {
            (false, true) => self.loosen.push(undeclared(true)),
            (true, false) => self.tighten.push(undeclared(false)),
            _ => {}
        }
        for (name, wanted) in new.properties {
            let Some(found) = old.properties.get(name) else {
                self.add(on, name, wanted);
                self.index(on, name, wanted);
                continue;
            };
            if found.kind != wanted.kind {
                let message = format!(
                    "the kind of {}.{name} differs; add a new property, backfill it, and drop the old one",
                    on.name()
                );
                return Err(CatalogError::new(CatalogCode::UnsupportedChange, message));
            }
            let target = || (on.clone(), name.clone());
            if wanted.optional && !found.optional {
                let (on, name) = target();
                self.loosen.push(Change::RelaxProperty { on, name });
            }
            if found.optional && !wanted.optional {
                let (on, name) = target();
                self.tighten.push(Change::RequireProperty { on, name });
            }
            if (found.index.is_some(), found.unique) != (wanted.index.is_some(), wanted.unique) {
                if found.index.is_some() {
                    let (on, name) = target();
                    self.drop_indexes.push(Change::DropIndex { on, name });
                }
                self.index(on, name, wanted);
            }
        }
        for (name, found) in old.properties {
            if !new.properties.contains_key(name) {
                if found.index.is_some() {
                    self.drop_indexes.push(Change::DropIndex {
                        on: on.clone(),
                        name: name.clone(),
                    });
                }
                self.drop_properties.push(Change::DropProperty {
                    on: on.clone(),
                    name: name.clone(),
                });
            }
        }
        Ok(())
    }
}

fn kind_of(catalog: &Catalog, on: &Target, name: &str) -> Option<Kind> {
    let properties = match on {
        Target::Node(type_name) => &catalog.node_type(type_name)?.properties,
        Target::Relationship(type_name) => &catalog.relationship_type(type_name)?.properties,
    };
    Some(properties.get(name)?.kind)
}

/// Where a diff drops a property and adds one of the same kind on the same type,
/// which a person may want to rewrite as a rename. `current` is the catalog the
/// diff started from.
pub fn rename_hints(current: &Catalog, changes: &[Change]) -> Vec<String> {
    let mut hints = Vec::new();
    for dropped in changes {
        let Change::DropProperty { on, name } = dropped else {
            continue;
        };
        for added in changes {
            if let Change::AddProperty {
                on: to,
                name: new_name,
                kind,
                ..
            } = added
                && to == on
                && kind_of(current, on, name) == Some(*kind)
            {
                hints.push(format!(
                    "{}.{name} is dropped and {new_name} is added with the same kind. \
                     If it is a rename, use `rename_property`, which keeps the values.",
                    on.name()
                ));
            }
        }
    }
    hints
}
