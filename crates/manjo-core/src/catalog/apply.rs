//! What each migration step does to the catalog, without looking at data.

use std::collections::BTreeMap;

use super::{
    Catalog, CatalogId, ENDPOINTS, NodeType, PROPERTIES, Property, RelationshipType, TYPES,
};
use crate::{CatalogCode, CatalogError, Change, Target};

type Result<T = ()> = std::result::Result<T, CatalogError>;

fn unknown(what: &str, name: &str) -> CatalogError {
    let message = format!("there is no {what} `{name}`");
    CatalogError::new(CatalogCode::UnknownObject, message)
}

fn taken(what: impl std::fmt::Display) -> CatalogError {
    CatalogError::new(CatalogCode::NameTaken, format!("{what} exists already"))
}

fn full(what: &str, limit: usize) -> CatalogError {
    let message = format!("at most {limit} {what}");
    CatalogError::new(CatalogCode::InvalidMigration, message)
}

impl Catalog {
    pub(super) fn new_id(&mut self) -> CatalogId {
        self.last_id += 1;
        CatalogId(self.last_id)
    }

    fn node_id(&self, name: &str) -> Result<CatalogId> {
        let found = self.node_types.get(name).map(|t| t.id);
        found.ok_or_else(|| unknown("node type", name))
    }

    fn relationship(&mut self, name: &str) -> Result<&mut RelationshipType> {
        let found = self.relationship_types.get_mut(name);
        found.ok_or_else(|| unknown("relationship type", name))
    }

    /// The declared properties of a type, and whether it allows others.
    fn parts(&mut self, on: &Target) -> Result<(&mut BTreeMap<String, Property>, &mut bool)> {
        match on {
            Target::Node(name) => {
                let found = self.node_types.get_mut(name);
                let found = found.ok_or_else(|| unknown("node type", name))?;
                Ok((&mut found.properties, &mut found.allows_undeclared))
            }
            Target::Relationship(name) => {
                let found = self.relationship(name)?;
                Ok((&mut found.properties, &mut found.allows_undeclared))
            }
        }
    }

    fn property(&mut self, on: &Target, name: &str) -> Result<&mut Property> {
        let found = self.parts(on)?.0.get_mut(name);
        found.ok_or_else(|| unknown("property", name))
    }

    /// Applies one step. A step that fails leaves the catalog partly changed, so
    /// apply a migration to a copy.
    ///
    /// # Errors
    ///
    /// A name that is taken or unknown, or something that depends on what the
    /// step would drop. Whether data allows the step is not checked here.
    pub fn apply(&mut self, change: &Change) -> Result {
        match change {
            Change::CreateNodeType {
                name,
                allows_undeclared,
            } => {
                if self.node_types.contains_key(name) {
                    return Err(taken(format!("node type `{name}`")));
                }
                if self.node_types.len() == TYPES {
                    return Err(full("node types", TYPES));
                }
                let node_type = NodeType {
                    id: self.new_id(),
                    allows_undeclared: *allows_undeclared,
                    properties: BTreeMap::new(),
                };
                self.node_types.insert(name.clone(), node_type);
            }
            Change::CreateRelationshipType {
                name,
                allows_undeclared,
                endpoints,
            } => {
                if self.relationship_types.contains_key(name) {
                    return Err(taken(format!("relationship type `{name}`")));
                }
                if self.relationship_types.len() == TYPES {
                    return Err(full("relationship types", TYPES));
                }
                if endpoints.len() > ENDPOINTS {
                    return Err(full("endpoint pairs", ENDPOINTS));
                }
                let id = self.new_id();
                let mut pairs = BTreeMap::new();
                for (from, to) in endpoints {
                    let pair = (self.node_id(from)?, self.node_id(to)?);
                    if pairs.insert(pair, self.new_id()).is_some() {
                        return Err(taken(format!("the pair {from} → {to}")));
                    }
                }
                let relationship_type = RelationshipType {
                    id,
                    allows_undeclared: *allows_undeclared,
                    properties: BTreeMap::new(),
                    endpoints: pairs,
                };
                self.relationship_types
                    .insert(name.clone(), relationship_type);
            }
            Change::AddEndpoint { name, from, to } => {
                let pair = (self.node_id(from)?, self.node_id(to)?);
                let id = self.new_id();
                let relationship = self.relationship(name)?;
                if relationship.endpoints.len() == ENDPOINTS {
                    return Err(full("endpoint pairs", ENDPOINTS));
                }
                if relationship.endpoints.insert(pair, id).is_some() {
                    return Err(taken(format!("the pair {from} → {to}")));
                }
            }
            Change::RemoveEndpoint { name, from, to } => {
                let pair = (self.node_id(from)?, self.node_id(to)?);
                let removed = self.relationship(name)?.endpoints.remove(&pair);
                if removed.is_none() {
                    return Err(unknown("endpoint pair", &format!("{from} → {to}")));
                }
            }
            Change::AddProperty {
                on,
                name,
                kind,
                optional,
            } => {
                let properties = self.parts(on)?.0;
                if properties.contains_key(name) {
                    return Err(taken(format!("property `{name}`")));
                }
                if properties.len() == PROPERTIES {
                    return Err(full("properties on a type", PROPERTIES));
                }
                let property = Property {
                    id: self.new_id(),
                    kind: *kind,
                    optional: *optional,
                    unique: false,
                    index: None,
                };
                self.parts(on)?.0.insert(name.clone(), property);
            }
            Change::RelaxProperty { on, name } => self.property(on, name)?.optional = true,
            Change::RequireProperty { on, name } => self.property(on, name)?.optional = false,
            Change::DropProperty { on, name } => {
                if self.property(on, name)?.index.is_some() {
                    let message = format!("the index on `{name}` depends on it; drop it first");
                    return Err(CatalogError::new(CatalogCode::DependentObjects, message));
                }
                self.parts(on)?.0.remove(name);
            }
            Change::RenameProperty { on, from, to } => {
                let properties = self.parts(on)?.0;
                if properties.contains_key(to) {
                    return Err(taken(format!("property `{to}`")));
                }
                let property = properties.remove(from);
                let property = property.ok_or_else(|| unknown("property", from))?;
                properties.insert(to.clone(), property);
            }
            Change::SetUndeclared { on, allow } => *self.parts(on)?.1 = *allow,
            Change::CreateIndex { on, name, unique } => {
                let id = self.new_id();
                let property = self.property(on, name)?;
                if property.index.is_some() {
                    return Err(taken(format!("an index on `{name}`")));
                }
                property.index = Some(id);
                property.unique = *unique;
            }
            Change::DropIndex { on, name } => {
                let property = self.property(on, name)?;
                if property.index.is_none() {
                    return Err(unknown("index on", name));
                }
                property.index = None;
                property.unique = false;
            }
            Change::RenameType { from, to } => match from {
                Target::Node(name) => {
                    if self.node_types.contains_key(to) {
                        return Err(taken(format!("node type `{to}`")));
                    }
                    let found = self.node_types.remove(name);
                    let found = found.ok_or_else(|| unknown("node type", name))?;
                    self.node_types.insert(to.clone(), found);
                }
                Target::Relationship(name) => {
                    if self.relationship_types.contains_key(to) {
                        return Err(taken(format!("relationship type `{to}`")));
                    }
                    let found = self.relationship_types.remove(name);
                    let found = found.ok_or_else(|| unknown("relationship type", name))?;
                    self.relationship_types.insert(to.clone(), found);
                }
            },
            Change::DropType(Target::Node(name)) => {
                let id = self.node_id(name)?;
                let dependents: Vec<&str> = self
                    .relationship_types
                    .iter()
                    .filter(|(_, r)| r.endpoints().any(|(a, b)| a == id || b == id))
                    .map(|(name, _)| name.as_str())
                    .collect();
                if !dependents.is_empty() {
                    let message = format!(
                        "endpoint pairs of {} name `{name}`; remove them first",
                        dependents.join(", ")
                    );
                    return Err(CatalogError::new(CatalogCode::DependentObjects, message));
                }
                self.node_types.remove(name);
            }
            Change::DropType(Target::Relationship(name)) => {
                let found = self.relationship_types.remove(name);
                found.ok_or_else(|| unknown("relationship type", name))?;
            }
        }
        Ok(())
    }

    /// What must hold once every step of a migration has run.
    ///
    /// # Errors
    ///
    /// A relationship type with no endpoint pair.
    pub fn check_complete(&self) -> Result {
        let empty = self
            .relationship_types
            .iter()
            .find(|(_, r)| r.endpoints.is_empty());
        match empty {
            Some((name, _)) => {
                let message = format!("`{name}` would have no endpoint pair");
                Err(CatalogError::new(CatalogCode::InvalidMigration, message))
            }
            None => Ok(()),
        }
    }
}
