//! How a read runs (plan §9.4). The rules are fixed, so a document always gets the
//! same plan for the same schema.

use manjo_core::{Catalog, CatalogId, Comparator, Kind, Value};
use manjo_graph::layout::Direction;
use manjo_mql::ast::Direction as Written;
use manjo_mql::ir::{Bound, Expr, Op, Property, ReadPlan, Term};
use manjo_mql::{Span, exact_float};

use crate::snapshot::declared;

/// Where the starting nodes come from.
#[derive(Debug)]
pub(crate) enum Access<'b> {
    /// The node with this ID.
    IdSeek(&'b Term),
    /// The nodes with this value of an indexed property.
    ValueSeek {
        property: CatalogId,
        name: &'b str,
        kind: Kind,
        /// There is at most one.
        unique: bool,
        value: &'b Term,
    },
    /// Every node of the type.
    TypeScan,
}

/// What must be true once enough is known, from one `where`.
#[derive(Debug)]
pub(crate) struct Filter<'b> {
    pub parts: Vec<&'b Expr>,
    pub span: Span,
    /// Its number among the operators.
    pub op: usize,
}

/// One `follow`.
#[derive(Debug)]
pub(crate) struct Expand {
    pub from: usize,
    pub edge: usize,
    pub to: usize,
    pub direction: Direction,
    pub type_id: CatalogId,
    pub to_type: CatalogId,
    /// Whether the schema already says that each node reached has the right type.
    pub sure: bool,
    pub span: Span,
}

/// A step that fills slots, and what can be tested right after it.
#[derive(Debug)]
pub(crate) struct Stage<'b> {
    /// `None` for the starting node.
    pub expand: Option<Expand>,
    /// Its number among the operators.
    pub op: usize,
    pub filters: Vec<Filter<'b>>,
}

#[derive(Debug)]
pub(crate) struct Plan<'b> {
    pub read: &'b ReadPlan,
    pub access: Access<'b>,
    /// The clause that decided it.
    pub access_span: Span,
    pub stages: Vec<Stage<'b>>,
    /// The number of `Project` among the operators. `Distinct`, if there is one, and
    /// `Limit` come after it.
    pub project: usize,
}

/// The parts of a predicate that must each be true.
fn parts<'b>(expr: &'b Expr, found: &mut Vec<&'b Expr>) {
    match expr {
        Expr::All(all) => all.iter().for_each(|part| parts(part, found)),
        _ => found.push(expr),
    }
}

/// The highest slot that a predicate reads.
fn highest(expr: &Expr) -> usize {
    match expr {
        Expr::Compare { left, right, .. } => match right {
            Term::Property(right) => left.slot.max(right.slot),
            _ => left.slot,
        },
        Expr::Present { property, .. } => property.slot,
        Expr::Not(inner) => highest(inner),
        Expr::All(all) | Expr::Any(all) => all.iter().map(highest).max().unwrap_or(0),
    }
}

impl<'b> Plan<'b> {
    pub fn new(bound: &'b Bound, read: &'b ReadPlan, catalog: &Catalog) -> Self {
        let variables = &bound.variables;
        let mut stages = vec![Stage {
            expand: None,
            op: 0,
            filters: Vec::new(),
        }];
        for op in &read.ops {
            if let Op::Expand {
                from,
                edge,
                to,
                direction,
                span,
            } = op
            {
                let (type_id, to_type) = (variables[*edge].type_id, variables[*to].type_id);
                let direction = match direction {
                    Written::To => Direction::Out,
                    Written::From => Direction::In,
                };
                let sure = only_reaches(
                    catalog,
                    type_id,
                    direction,
                    variables[*from].type_id,
                    to_type,
                );
                let expand = Expand {
                    from: *from,
                    edge: *edge,
                    to: *to,
                    direction,
                    type_id,
                    to_type,
                    sure,
                    span: *span,
                };
                stages.push(Stage {
                    expand: Some(expand),
                    op: 0,
                    filters: Vec::new(),
                });
            }
        }

        let mut all = Vec::new();
        for op in &read.ops {
            let Op::Filter { expr, span } = op else {
                continue;
            };
            let mut found = Vec::new();
            parts(expr, &mut found);
            for part in found {
                all.push((part, *span));
                let slot = highest(part);
                let full = |stage: &&mut Stage<'_>| match &stage.expand {
                    None => slot == 0,
                    Some(expand) => slot <= expand.edge.max(expand.to),
                };
                let stage = stages.iter_mut().find(full);
                let filters = &mut stage.expect("the binder checks each alias").filters;
                match filters.last_mut().filter(|last| last.span == *span) {
                    Some(last) => last.parts.push(part),
                    None => filters.push(Filter {
                        parts: vec![part],
                        span: *span,
                        op: 0,
                    }),
                }
            }
        }

        let mut project = 0;
        for stage in &mut stages {
            stage.op = project;
            project += 1;
            for filter in &mut stage.filters {
                filter.op = project;
                project += 1;
            }
        }
        let (access, access_span) = access(bound, catalog, &all, read.span);
        Self {
            read,
            access,
            access_span,
            stages,
            project,
        }
    }
}

/// By ID, else by a unique property, else by an indexed one, else all of the type.
/// Among equals, the first in the document.
fn access<'b>(
    bound: &Bound,
    catalog: &Catalog,
    all: &[(&'b Expr, Span)],
    find: Span,
) -> (Access<'b>, Span) {
    let root = declared(catalog, bound.variables[0].type_id);
    let mut best = (Access::TypeScan, find);
    for (part, span) in all {
        let Expr::Compare {
            left,
            comparator: Comparator::Equal,
            right,
        } = part
        else {
            continue;
        };
        if left.slot != 0 || matches!(right, Term::Property(_)) {
            continue;
        }
        match &left.property {
            Property::Id => return (Access::IdSeek(right), *span),
            Property::Stored { name, id: Some(_) } => {
                let Some(property) = root.and_then(|all| all.get(name)) else {
                    continue;
                };
                let better = match best.0 {
                    Access::TypeScan => property.index.is_some(),
                    Access::ValueSeek { unique, .. } => property.unique && !unique,
                    Access::IdSeek(_) => false,
                };
                if better {
                    let access = Access::ValueSeek {
                        property: property.id,
                        name,
                        kind: property.kind,
                        unique: property.unique,
                        value: right,
                    };
                    best = (access, *span);
                }
            }
            _ => {}
        }
    }
    best
}

/// Whether edges of this type, from nodes of one type, end only at nodes of another.
fn only_reaches(
    catalog: &Catalog,
    type_id: CatalogId,
    direction: Direction,
    near: CatalogId,
    far: CatalogId,
) -> bool {
    let mut types = catalog.relationship_types();
    let Some((_, found)) = types.find(|(_, found)| found.id == type_id) else {
        return false;
    };
    let ends = found.endpoints().map(|(from, to)| match direction {
        Direction::Out => (from, to),
        Direction::In => (to, from),
    });
    let mut reached = ends.filter(|(from, _)| *from == near).map(|(_, to)| to);
    reached.all(|to| to == far)
}

/// The value that an index of this kind holds for a constant that is equal to it,
/// or `None` if no value of the kind is. `=` compares integers with floats.
pub(crate) fn index_value(kind: Kind, value: &Value) -> Option<Value> {
    match (kind, value) {
        (Kind::Boolean, Value::Bool(_))
        | (Kind::Int, Value::Int(_))
        | (Kind::Float, Value::Float(_))
        | (Kind::String, Value::String(_)) => Some(value.clone()),
        (Kind::Float, Value::Int(int)) => exact_float(*int).map(Value::Float),
        (Kind::Int, Value::Float(_)) => match whole(value) {
            Value::Int(int) => Some(Value::Int(int)),
            _ => None,
        },
        _ => None,
    }
}

/// An integer for a float that is one, so that equal numbers are the same value.
pub(crate) fn whole(value: &Value) -> Value {
    if let Value::Float(float) = value {
        // Every float in this range that is a whole number is an `i64`.
        const LIMIT: f64 = 9_223_372_036_854_775_808.0;
        let float = float.get();
        if float.fract() == 0.0 && (-LIMIT..LIMIT).contains(&float) {
            return Value::Int(float as i64);
        }
    }
    value.clone()
}

#[cfg(test)]
mod tests {
    use manjo_core::Float;

    use super::*;

    #[test]
    fn numbers_are_found_whatever_their_kind() {
        let float = |f| Value::Float(Float::new(f).unwrap());
        let int = Value::Int;
        assert_eq!(index_value(Kind::Int, &float(3.0)), Some(int(3)));
        assert_eq!(index_value(Kind::Int, &float(3.5)), None);
        assert_eq!(index_value(Kind::Int, &float(1e300)), None);
        assert_eq!(index_value(Kind::Float, &int(3)), Some(float(3.0)));
        // No float is equal to it.
        assert_eq!(index_value(Kind::Float, &int((1 << 53) + 1)), None);
        assert_eq!(index_value(Kind::String, &int(3)), None);
        let lowest = -9_223_372_036_854_775_808.0;
        assert_eq!(whole(&float(lowest)), int(i64::MIN));
        assert_eq!(whole(&float(-lowest)), float(-lowest));
    }
}
