//! What the variables of a document hold, and whether a predicate is true of them
//! (RFC-0002 §5, plan §8.5).

use std::rc::Rc;

use manjo_core::{Comparator, Operand, Truth, Value, compare};
use manjo_graph::layout::{EdgeRecord, NodeRecord, Properties, PropertyKey};
use manjo_graph::store::Write;
use manjo_graph::{Element, Transaction};
use manjo_mql::ir::{Constant, Expr, Property, PropertyUse, Term, Variable};

/// Where records come from.
pub(crate) trait Records {
    fn node(&self, id: manjo_core::NodeId) -> manjo_graph::Result<Option<Rc<NodeRecord>>>;
    fn edge(&self, id: manjo_core::EdgeId) -> manjo_graph::Result<Option<Rc<EdgeRecord>>>;
}

impl<W: Write> Records for Transaction<'_, W> {
    fn node(&self, id: manjo_core::NodeId) -> manjo_graph::Result<Option<Rc<NodeRecord>>> {
        Ok(Transaction::node(self, id)?.map(Rc::new))
    }

    fn edge(&self, id: manjo_core::EdgeId) -> manjo_graph::Result<Option<Rc<EdgeRecord>>> {
        Ok(Transaction::edge(self, id)?.map(Rc::new))
    }
}

/// A value as results show it, where an ID is a string.
pub(crate) fn shown(constant: Constant) -> Value {
    match constant {
        Constant::Value(value) => value,
        Constant::Node(id) => Value::String(id.to_string()),
        Constant::Edge(id) => Value::String(id.to_string()),
    }
}

/// One edge that has been read already, for a condition that looks at nothing else.
pub(crate) struct Alone(pub Rc<EdgeRecord>);

impl Records for Alone {
    fn node(&self, _: manjo_core::NodeId) -> manjo_graph::Result<Option<Rc<NodeRecord>>> {
        Ok(None)
    }

    fn edge(&self, _: manjo_core::EdgeId) -> manjo_graph::Result<Option<Rc<EdgeRecord>>> {
        Ok(Some(Rc::clone(&self.0)))
    }
}

/// The variables of a document, its arguments, and what the variables hold.
pub(crate) struct Scope<'a, R> {
    pub records: &'a R,
    pub variables: &'a [Variable],
    pub arguments: &'a [Constant],
    pub slots: &'a [Option<Element>],
}

/// How a property is stored.
pub(crate) fn key_of(property: &Property) -> Option<PropertyKey> {
    match property {
        Property::Stored { id: Some(id), .. } => Some(PropertyKey::Declared(*id)),
        Property::Stored { name, id: None } => Some(PropertyKey::Undeclared(name.clone())),
        Property::Id | Property::Type | Property::From | Property::To => None,
    }
}

impl<R: Records> Scope<'_, R> {
    /// The value of a property, or `None` if it is missing.
    pub fn value(&self, used: &PropertyUse) -> manjo_graph::Result<Option<Constant>> {
        let Some(element) = self.slots[used.slot] else {
            return Ok(None);
        };
        let from = |properties: &Properties| {
            let value = properties.get(&key_of(&used.property)?);
            value.cloned().map(Constant::Value)
        };
        Ok(match (&used.property, element) {
            (Property::Id, Element::Node(id)) => Some(Constant::Node(id)),
            (Property::Id, Element::Edge(id)) => Some(Constant::Edge(id)),
            (Property::Type, _) => {
                let name = self.variables[used.slot].type_name.clone();
                Some(Constant::Value(Value::String(name)))
            }
            (Property::From, Element::Edge(id)) => {
                self.records.edge(id)?.map(|edge| Constant::Node(edge.from))
            }
            (Property::To, Element::Edge(id)) => {
                self.records.edge(id)?.map(|edge| Constant::Node(edge.to))
            }
            (Property::From | Property::To, Element::Node(_)) => None,
            (Property::Stored { .. }, Element::Node(id)) => self
                .records
                .node(id)?
                .and_then(|node| from(&node.properties)),
            (Property::Stored { .. }, Element::Edge(id)) => self
                .records
                .edge(id)?
                .and_then(|edge| from(&edge.properties)),
        })
    }

    fn term(&self, term: &Term) -> manjo_graph::Result<Option<Constant>> {
        match term {
            Term::Property(used) => self.value(used),
            Term::Constant(constant) => Ok(Some(constant.clone())),
            Term::Parameter(index) => Ok(Some(self.arguments[*index].clone())),
        }
    }

    /// Whether a predicate is true, false, or unknown. A part that cannot change the
    /// answer is not read.
    pub fn truth(&self, expr: &Expr) -> manjo_graph::Result<Truth> {
        Ok(match expr {
            Expr::Compare {
                left,
                comparator,
                right,
            } => holds(
                *comparator,
                self.value(left)?.as_ref(),
                self.term(right)?.as_ref(),
            ),
            Expr::Present { property, present } => {
                Truth::from(self.value(property)?.is_some() == *present)
            }
            Expr::Not(inner) => !self.truth(inner)?,
            Expr::All(parts) => {
                let mut all = Truth::True;
                for part in parts {
                    all = all.and(self.truth(part)?);
                    if all == Truth::False {
                        break;
                    }
                }
                all
            }
            Expr::Any(parts) => {
                let mut any = Truth::False;
                for part in parts {
                    any = any.or(self.truth(part)?);
                    if any == Truth::True {
                        break;
                    }
                }
                any
            }
        })
    }
}

fn holds(comparator: Comparator, left: Option<&Constant>, right: Option<&Constant>) -> Truth {
    compare(comparator, left.map(operand), right.map(operand))
}

fn operand(constant: &Constant) -> Operand<'_> {
    match constant {
        Constant::Value(value) => Operand::Value(value),
        Constant::Node(id) => Operand::Node(*id),
        Constant::Edge(id) => Operand::Edge(*id),
    }
}
