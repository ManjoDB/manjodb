//! Gives a syntax tree its meaning against a catalog (RFC-0002 §3). One pass in
//! source order, so the first error found is the first in the document.

use std::collections::BTreeMap;

use manjo_core::{Catalog, CatalogId, Comparator, Property as Declared, Value};

use crate::ast::{
    Binding, Clause, Direction, Document, ElementKind, Field, Follow, Name, Operand, Predicate,
    PropertyRef, Read, Step, StepKind, ValueExpr, Write,
};
use crate::ir::{
    Bound, BoundStep, Column, Condition, Conditions, Constant, Expr, Op, Parameter, Property,
    PropertyUse, ReadPlan, Statement, Term, Ty, Variable, WriteOp, WritePlan,
};
use crate::params::exact_float;
use crate::parser::parse_condition;
use crate::{Code, Diagnostic, Span, parse, position};

const PARAMETERS: usize = 256;
/// The rows a read returns without `take` (RFC-0002 §5.1).
pub(crate) const DEFAULT_TAKE: u32 = 100;

type Result<T, E = Diagnostic> = std::result::Result<T, E>;

/// Parses and binds one document.
///
/// # Errors
///
/// The first lexical or syntax error, then the first binding or type error, then
/// a parameter used as two kinds.
pub fn compile(source: &str, catalog: &Catalog) -> Result<Bound> {
    bind(source, &parse(source)?, catalog)
}

/// Binds a parsed document. `source` is the text it was parsed from.
///
/// # Errors
///
/// The first binding or type error, then a parameter used as two kinds.
pub fn bind(source: &str, document: &Document, catalog: &Catalog) -> Result<Bound> {
    let mut binder = Binder::new(source, catalog);
    let statement = match document {
        Document::Read(read) => Statement::Read(binder.read(read)?),
        Document::Write(write) => Statement::Write(binder.write(write)?),
    };
    match binder.conflict {
        Some(conflict) => Err(conflict),
        None => Ok(Bound {
            variables: binder.variables,
            parameters: binder.parameters,
            statement,
        }),
    }
}

/// Parses and binds the conditions of one path request (RFC-0010), each given with the
/// relationship type of the edge that it calls `e`.
///
/// # Errors
///
/// The place in the list of the first condition with an error, and that error. Then a
/// parameter that two uses need as two kinds.
pub fn conditions(
    given: &[(&str, &str)],
    catalog: &Catalog,
) -> Result<Conditions, (usize, Diagnostic)> {
    let mut binder = Binder::new("", catalog);
    let mut conflict = None;
    let mut all = Vec::with_capacity(given.len());
    for (at, &(source, of)) in given.iter().enumerate() {
        binder.source = source;
        let condition = binder.condition(source, of).map_err(|error| (at, error))?;
        all.push(condition);
        conflict = conflict.or(binder.conflict.take().map(|error| (at, error)));
    }
    match conflict {
        Some(conflict) => Err(conflict),
        None => Ok(Conditions {
            all,
            parameters: binder.parameters,
        }),
    }
}

fn error(code: Code, span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code,
        span,
        message: message.into(),
        related: Vec::new(),
    }
}

fn kind_word(kind: ElementKind) -> &'static str {
    match kind {
        ElementKind::Node => "a node",
        ElementKind::Edge => "an edge",
    }
}

fn ty_of(declared: &Declared) -> Ty {
    match declared.kind {
        manjo_core::Kind::Boolean => Ty::Boolean,
        manjo_core::Kind::Int => Ty::Int,
        manjo_core::Kind::Float => Ty::Float,
        manjo_core::Kind::String => Ty::String,
    }
}

fn ty_of_value(value: &Value) -> Ty {
    match value {
        Value::Bool(_) => Ty::Boolean,
        Value::Int(_) => Ty::Int,
        Value::Float(_) => Ty::Float,
        Value::String(_) => Ty::String,
    }
}

fn comparable(left: Ty, right: Ty) -> bool {
    left == right
        || left == Ty::Unknown
        || right == Ty::Unknown
        || matches!((left, right), (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int))
}

/// The closest of `known` to a misspelled name, within two edits.
fn nearest<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    known
        .map(|candidate| (distance(name, candidate), candidate))
        .filter(|(distance, _)| *distance <= 2)
        .min()
        .map(|(_, candidate)| candidate)
}

/// The number of insertions, deletions, and substitutions between two names.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let substituted = diagonal + usize::from(x != *y);
            diagonal = row[j + 1];
            row[j + 1] = substituted.min(row[j] + 1).min(row[j + 1] + 1);
        }
    }
    row[b.len()]
}

/// A suffix for a message about a name that was not found.
fn suggestion<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> String {
    nearest(name, known).map_or_else(String::new, |found| format!("; did you mean `{found}`?"))
}

struct Binder<'a> {
    source: &'a str,
    catalog: &'a Catalog,
    variables: Vec<Variable>,
    /// Where each slot was bound.
    bound_at: Vec<Span>,
    /// Where each removed slot was removed.
    removed_at: BTreeMap<usize, Span>,
    parameters: Vec<Parameter>,
    /// Reported only if nothing else is wrong.
    conflict: Option<Diagnostic>,
}

impl<'a> Binder<'a> {
    fn new(source: &'a str, catalog: &'a Catalog) -> Self {
        Self {
            source,
            catalog,
            variables: Vec::new(),
            bound_at: Vec::new(),
            removed_at: BTreeMap::new(),
            parameters: Vec::new(),
            conflict: None,
        }
    }

    /// One condition on an edge of a type. Only parameters outlast it.
    fn condition(&mut self, source: &str, of: &str) -> Result<Condition> {
        let predicate = parse_condition(source)?;
        let name = |text: &str| Name {
            text: text.to_owned(),
            span: Span::default(),
        };
        self.variables.clear();
        self.bound_at.clear();
        let slot = self.declare(Some(&name("e")), ElementKind::Edge, &name(of))?;
        let expr = self.expr(&predicate)?;
        Ok(Condition {
            edge: self.variables.swap_remove(slot),
            expr,
        })
    }
}

impl Binder<'_> {
    fn line(&self, span: Span) -> usize {
        position(self.source, span.start).0
    }

    /// The slot of an alias that is bound and not removed.
    fn lookup(&self, name: &Name, wanted: Option<ElementKind>) -> Result<usize> {
        let slot = self
            .variables
            .iter()
            .position(|v| v.name.as_deref() == Some(name.text.as_str()));
        let Some(slot) = slot else {
            return Err(self.unbound(name, wanted));
        };
        if let Some(&removal) = self.removed_at.get(&slot) {
            let message = format!("`{}` was removed on line {}", name.text, self.line(removal));
            let mut diagnostic = error(Code::RemovedAlias, name.span, message);
            diagnostic.related.push(removal);
            return Err(diagnostic);
        }
        Ok(slot)
    }

    fn unbound(&self, name: &Name, wanted: Option<ElementKind>) -> Diagnostic {
        let aliases: Vec<&str> = self
            .variables
            .iter()
            .filter(|v| wanted.is_none_or(|kind| v.kind == kind))
            .filter_map(|v| v.name.as_deref())
            .collect();
        let listed: Vec<String> = aliases.iter().map(|a| format!("`{a}`")).collect();
        let kind = match wanted {
            Some(ElementKind::Node) => "node aliases",
            Some(ElementKind::Edge) => "edge aliases",
            None => "aliases",
        };
        let message = format!(
            "`{}` is not bound. Bound {kind} here: {}{}",
            name.text,
            if listed.is_empty() {
                "none".to_owned()
            } else {
                listed.join(", ")
            },
            suggestion(&name.text, aliases.into_iter()),
        );
        error(Code::UnboundName, name.span, message)
    }

    /// The slot of an alias that must be a node, or must be an edge.
    fn element(&self, name: &Name, kind: ElementKind, step: &str) -> Result<usize> {
        let slot = self.lookup(name, Some(kind))?;
        let found = self.variables[slot].kind;
        if found == kind {
            return Ok(slot);
        }
        let bound_at = self.bound_at[slot];
        let message = format!(
            "{step} {}; `{}` is {} (bound at line {})",
            kind_word(kind),
            name.text,
            kind_word(found),
            self.line(bound_at),
        );
        let mut diagnostic = error(Code::WrongBindingKind, name.span, message);
        diagnostic.related.push(bound_at);
        Err(diagnostic)
    }

    fn check_new(&self, alias: &Name) -> Result<()> {
        let earlier = self
            .variables
            .iter()
            .position(|v| v.name.as_deref() == Some(alias.text.as_str()));
        let Some(slot) = earlier else { return Ok(()) };
        let message = format!(
            "`{}` is already bound on line {}",
            alias.text,
            self.line(self.bound_at[slot])
        );
        let mut diagnostic = error(Code::DuplicateBinding, alias.span, message);
        diagnostic.related.push(self.bound_at[slot]);
        Err(diagnostic)
    }

    /// Adds a slot for a node or edge of the named type.
    fn declare(
        &mut self,
        alias: Option<&Name>,
        kind: ElementKind,
        type_name: &Name,
    ) -> Result<usize> {
        if let Some(alias) = alias {
            self.check_new(alias)?;
        }
        let name = type_name.text.as_str();
        let type_id = match kind {
            ElementKind::Node => self.catalog.node_type(name).map(|t| t.id),
            ElementKind::Edge => self.catalog.relationship_type(name).map(|t| t.id),
        };
        let Some(type_id) = type_id else {
            let what = match kind {
                ElementKind::Node => "node type",
                ElementKind::Edge => "relationship type",
            };
            let message = format!("the schema has no {what} `{name}`");
            return Err(error(Code::UnknownType, type_name.span, message));
        };
        self.variables.push(Variable {
            name: alias.map(|a| a.text.clone()),
            kind,
            type_id,
            type_name: name.to_owned(),
        });
        self.bound_at.push(alias.unwrap_or(type_name).span);
        Ok(self.variables.len() - 1)
    }

    fn declare_binding(&mut self, binding: &Binding, kind: ElementKind) -> Result<usize> {
        self.declare(Some(&binding.alias), kind, &binding.type_name)
    }

    /// Whether the type of a slot allows undeclared properties, and its declared ones.
    fn properties_of(&self, slot: usize) -> (bool, Option<&BTreeMap<String, Declared>>) {
        let variable = &self.variables[slot];
        let name = variable.type_name.as_str();
        match variable.kind {
            ElementKind::Node => self
                .catalog
                .node_type(name)
                .map_or((false, None), |node_type| {
                    (node_type.allows_undeclared, Some(&node_type.properties))
                }),
            ElementKind::Edge => {
                self.catalog
                    .relationship_type(name)
                    .map_or((false, None), |relationship_type| {
                        (
                            relationship_type.allows_undeclared,
                            Some(&relationship_type.properties),
                        )
                    })
            }
        }
    }

    /// What `name` means on the variable of a slot.
    fn member(&self, slot: usize, name: &Name) -> Result<PropertyUse> {
        let variable = &self.variables[slot];
        let edge = variable.kind == ElementKind::Edge;
        let used = |property, ty, nullable| {
            Ok(PropertyUse {
                slot,
                property,
                ty,
                nullable,
            })
        };
        match name.text.as_str() {
            "_id" => {
                return used(
                    Property::Id,
                    if edge { Ty::EdgeId } else { Ty::NodeId },
                    false,
                );
            }
            "_type" => return used(Property::Type, Ty::String, false),
            "_from" if edge => return used(Property::From, Ty::NodeId, false),
            "_to" if edge => return used(Property::To, Ty::NodeId, false),
            _ => {}
        }
        let (allows_undeclared, declared) = self.properties_of(slot);
        let stored = |id| Property::Stored {
            name: name.text.clone(),
            id,
        };
        if let Some(found) = declared.and_then(|d| d.get(&name.text)) {
            return used(stored(Some(found.id)), ty_of(found), found.optional);
        }
        if allows_undeclared && !name.text.starts_with(['_', '$']) {
            return used(stored(None), Ty::Unknown, true);
        }
        let known = declared
            .into_iter()
            .flat_map(|d| d.keys().map(String::as_str));
        let message = format!(
            "`{}` has no property `{}`{}",
            variable.type_name,
            name.text,
            suggestion(&name.text, known),
        );
        Err(error(Code::UnknownProperty, name.span, message))
    }

    fn property(&self, reference: &PropertyRef) -> Result<PropertyUse> {
        let slot = self.lookup(&reference.alias, None)?;
        self.member(slot, &reference.property)
    }

    /// The index of a parameter, which is used here as `ty`.
    fn parameter(&mut self, name: &Name, ty: Ty) -> Result<usize> {
        let found = self.parameters.iter().position(|p| p.name == name.text);
        let Some(index) = found else {
            if self.parameters.len() == PARAMETERS {
                let message = "at most 256 parameters";
                return Err(error(Code::LimitExceeded, name.span, message));
            }
            self.parameters.push(Parameter {
                name: name.text.clone(),
                ty,
                span: name.span,
            });
            return Ok(self.parameters.len() - 1);
        };
        let parameter = &mut self.parameters[index];
        if parameter.ty == Ty::Unknown {
            parameter.ty = ty;
        } else if ty != Ty::Unknown && ty != parameter.ty && self.conflict.is_none() {
            let message = format!(
                "`${}` is used as {} and as {}",
                name.text,
                parameter.ty.name(),
                ty.name()
            );
            let mut diagnostic = error(Code::ParameterKind, name.span, message);
            diagnostic.related.push(parameter.span);
            self.conflict = Some(diagnostic);
        }
        Ok(index)
    }

    /// A literal or parameter where a value of `ty` is expected: an ID, or a
    /// value to store. `at` is where a mismatch is reported.
    fn value(&mut self, value: &ValueExpr, ty: Ty, at: Option<Span>) -> Result<Term> {
        let (literal, span) = match value {
            ValueExpr::Parameter(name) => return Ok(Term::Parameter(self.parameter(name, ty)?)),
            ValueExpr::Literal(literal, span) => (literal, *span),
        };
        let mismatch = || {
            let message = format!("expected a value of kind {}", ty.name());
            error(Code::TypeMismatch, at.unwrap_or(span), message)
        };
        let invalid = |_| {
            let message = "an ID is a decimal string, such as \"42\"";
            error(Code::InvalidId, span, message)
        };
        let constant = match (ty, literal) {
            (Ty::NodeId, Value::String(text)) => Constant::Node(text.parse().map_err(invalid)?),
            (Ty::EdgeId, Value::String(text)) => Constant::Edge(text.parse().map_err(invalid)?),
            (Ty::Float, Value::Int(int)) => {
                Constant::Value(Value::Float(exact_float(*int).ok_or_else(mismatch)?))
            }
            (ty, literal) if ty == Ty::Unknown || ty == ty_of_value(literal) => {
                Constant::Value(literal.clone())
            }
            _ => return Err(mismatch()),
        };
        Ok(Term::Constant(constant))
    }

    fn comparison(
        &mut self,
        left: &PropertyRef,
        comparator: Comparator,
        right: &Operand,
        span: Span,
    ) -> Result<Expr> {
        let left = self.property(left)?;
        let mismatch = |right: Ty| {
            let message = format!(
                "cannot compare {} with {} here",
                left.ty.name(),
                right.name()
            );
            error(Code::TypeMismatch, span, message)
        };
        let ordered = !matches!(comparator, Comparator::Equal | Comparator::NotEqual);
        let is_id = matches!(left.ty, Ty::NodeId | Ty::EdgeId);
        let (right, right_ty) = match right {
            Operand::Property(reference) => {
                let right = self.property(reference)?;
                if !comparable(left.ty, right.ty) {
                    return Err(mismatch(right.ty));
                }
                let ty = right.ty;
                (Term::Property(right), ty)
            }
            // An ID is written as a string, and a parameter takes its kind.
            Operand::Value(value @ ValueExpr::Parameter(_)) => {
                (self.value(value, left.ty, None)?, left.ty)
            }
            Operand::Value(value) if is_id => (self.value(value, left.ty, Some(span))?, left.ty),
            Operand::Value(ValueExpr::Literal(literal, _)) => {
                let ty = ty_of_value(literal);
                if !comparable(left.ty, ty) {
                    return Err(mismatch(ty));
                }
                (Term::Constant(Constant::Value(literal.clone())), ty)
            }
        };
        // Booleans have equality but no order (plan §8.5).
        if ordered && (left.ty == Ty::Boolean || right_ty == Ty::Boolean) {
            return Err(error(Code::TypeMismatch, span, "Booleans have no order"));
        }
        Ok(Expr::Compare {
            left,
            comparator,
            right,
        })
    }

    fn expr(&mut self, predicate: &Predicate) -> Result<Expr> {
        Ok(match predicate {
            Predicate::Compare {
                left,
                comparator,
                right,
                span,
            } => self.comparison(left, *comparator, right, *span)?,
            Predicate::Presence {
                property, present, ..
            } => Expr::Present {
                property: self.property(property)?,
                present: *present,
            },
            Predicate::Not(inner) => Expr::Not(Box::new(self.expr(inner)?)),
            Predicate::All(parts) => Expr::All(self.exprs(parts)?),
            Predicate::Any(parts) => Expr::Any(self.exprs(parts)?),
        })
    }

    fn exprs(&mut self, parts: &[Predicate]) -> Result<Vec<Expr>> {
        parts.iter().map(|part| self.expr(part)).collect()
    }

    /// The endpoint pairs of a relationship type, for a message.
    fn pairs(&self, relationship: &str) -> String {
        let name = |id: CatalogId| self.catalog.node_type_name(id).unwrap_or("?");
        let pairs: Vec<String> = self
            .catalog
            .relationship_type(relationship)
            .into_iter()
            .flat_map(|r| r.endpoints())
            .map(|(from, to)| format!("{} → {}", name(from), name(to)))
            .collect();
        pairs.join(", ")
    }

    /// Whether the schema lets an edge of slot `edge` go from one slot's type to another's.
    fn allows(&self, edge: usize, from: usize, to: usize) -> bool {
        self.catalog
            .relationship_type(&self.variables[edge].type_name)
            .is_some_and(|r| r.allows(self.variables[from].type_id, self.variables[to].type_id))
    }

    fn not_allowed(&self, edge_type: &Name, from: usize, to: usize, help: &str) -> Diagnostic {
        let message = format!(
            "{} does not connect {} → {}. Allowed: {}{help}",
            edge_type.text,
            self.variables[from].type_name,
            self.variables[to].type_name,
            self.pairs(&edge_type.text),
        );
        error(Code::EndpointNotAllowed, edge_type.span, message)
    }

    fn follow(&mut self, follow: &Follow) -> Result<Op> {
        let from = self.element(&follow.source, ElementKind::Node, "follow starts from")?;
        let edge = self.declare(
            follow.edge_alias.as_ref(),
            ElementKind::Edge,
            &follow.edge_type,
        )?;
        let to = self.declare_binding(&follow.target, ElementKind::Node)?;
        let (tail, head) = match follow.direction {
            Direction::To => (from, to),
            Direction::From => (to, from),
        };
        if self.allows(edge, tail, head) {
            return Ok(Op::Expand {
                from,
                edge,
                to,
                direction: follow.direction,
                span: follow.edge_type.span,
            });
        }
        let mut help = String::new();
        if self.allows(edge, head, tail) {
            let word = match follow.direction {
                Direction::To => "from",
                Direction::From => "to",
            };
            let alias = follow
                .edge_alias
                .as_ref()
                .map_or_else(String::new, |a| format!("{}: ", a.text));
            help = format!(
                ". Write `follow {} through {alias}{} {word} {}: {}`",
                follow.source.text,
                follow.edge_type.text,
                follow.target.alias.text,
                follow.target.type_name.text,
            );
        }
        Err(self.not_allowed(&follow.edge_type, tail, head, &help))
    }

    /// The columns of `show`. Their keys are unique (RFC-0002 §5.2).
    fn columns(&mut self, fields: &[Field]) -> Result<Vec<Column>> {
        let mut columns: Vec<Column> = Vec::with_capacity(fields.len());
        let mut written: Vec<Span> = Vec::with_capacity(fields.len());
        for field in fields {
            let property = self.property(&field.property)?;
            let reference = &field.property;
            let end = field
                .rename
                .as_ref()
                .unwrap_or(&reference.property)
                .span
                .end;
            let span = Span {
                start: reference.alias.span.start,
                end,
            };
            let key = match &field.rename {
                Some(rename) => rename.text.clone(),
                None => {
                    let name = reference.property.text.as_str();
                    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                        let message = "this name cannot be an output key; add one with `as`";
                        return Err(error(Code::KeyNeedsName, span, message));
                    }
                    let bare = name.strip_prefix('_').unwrap_or(name);
                    format!("{}_{bare}", reference.alias.text)
                }
            };
            if let Some(earlier) = columns.iter().position(|c| c.key == key) {
                let at = field.rename.as_ref().map_or(span, |r| r.span);
                let first = written[earlier];
                let message = format!(
                    "`{}` and `{}` both give the key `{key}`; rename one with `as`",
                    &self.source[first.start..first.end],
                    &self.source[span.start..span.end],
                );
                let mut diagnostic = error(Code::DuplicateOutputKey, at, message);
                diagnostic.related.push(first);
                return Err(diagnostic);
            }
            columns.push(Column { key, property });
            written.push(span);
        }
        Ok(columns)
    }

    fn read(&mut self, read: &Read) -> Result<ReadPlan> {
        self.declare_binding(&read.find, ElementKind::Node)?;
        let mut ops = Vec::with_capacity(read.clauses.len());
        for clause in &read.clauses {
            ops.push(match clause {
                Clause::Where(predicate) => Op::Filter {
                    expr: self.expr(predicate)?,
                    span: predicate.span(),
                },
                Clause::Follow(follow) => self.follow(follow)?,
            });
        }
        let columns = self.columns(&read.fields)?;
        let written = |field: Option<&Field>| {
            let field = field?;
            let last = field.rename.as_ref().unwrap_or(&field.property.property);
            Some((field.property.alias.span.start, last.span.end))
        };
        let start = written(read.fields.first()).map_or(0, |(start, _)| start);
        let end = written(read.fields.last()).map_or(0, |(_, end)| end);
        let mut limit = DEFAULT_TAKE;
        let mut after = None;
        if let Some(take) = &read.take {
            limit = take.count;
            if let Some(cursor) = &take.after {
                after = Some(self.parameter(cursor, Ty::String)?);
            }
        }
        Ok(ReadPlan {
            span: read.find.type_name.span,
            ops,
            distinct: read.distinct,
            columns,
            show: Span { start, end },
            limit,
            take: read.take.as_ref().map(|take| take.span),
            after,
        })
    }

    /// A property to `set` or `clear`, named at most once by the step.
    fn assignable(
        &self,
        reference: &PropertyRef,
        seen: &mut Vec<(usize, String, Span)>,
    ) -> Result<PropertyUse> {
        let property = self.property(reference)?;
        let name = &reference.property;
        if !matches!(property.property, Property::Stored { .. }) {
            let message = format!("`{}` cannot be assigned or cleared", name.text);
            return Err(error(Code::MetadataReadOnly, name.span, message));
        }
        let earlier = seen
            .iter()
            .find(|(slot, seen, _)| *slot == property.slot && *seen == name.text);
        if let Some((.., first)) = earlier {
            let message = format!("this step already names `{}`", name.text);
            let mut diagnostic = error(Code::DuplicateAssignment, name.span, message);
            diagnostic.related.push(*first);
            return Err(diagnostic);
        }
        seen.push((property.slot, name.text.clone(), name.span));
        Ok(property)
    }

    /// The property a `by` step finds its node or edge with.
    fn key(&self, slot: usize, name: &Name) -> Result<PropertyUse> {
        let key = self.member(slot, name)?;
        let unique = match (&key.property, self.properties_of(slot).1) {
            (Property::Id, _) => true,
            (Property::Stored { name, .. }, Some(declared)) => {
                declared.get(name).is_some_and(|p| p.unique)
            }
            _ => false,
        };
        if unique {
            return Ok(key);
        }
        let message = format!(
            "`by` needs `_id` or a unique property, and `{}` is not declared unique",
            name.text
        );
        Err(error(Code::PropertyNotUnique, name.span, message))
    }

    fn step(&mut self, step: &Step) -> Result<WriteOp> {
        Ok(match &step.kind {
            StepKind::Add(binding) => WriteOp::Add {
                slot: self.declare_binding(binding, ElementKind::Node)?,
            },
            StepKind::Bind {
                kind,
                binding,
                property,
                value,
            } => {
                let slot = self.declare_binding(binding, *kind)?;
                let key = self.key(slot, property)?;
                WriteOp::Match {
                    slot,
                    value: self.value(value, key.ty, None)?,
                    by: key.property,
                }
            }
            StepKind::Connect { from, edge, to } => {
                let tail = self.element(from, ElementKind::Node, "`connect` joins")?;
                let slot = self.declare_binding(edge, ElementKind::Edge)?;
                let head = self.element(to, ElementKind::Node, "`connect` joins")?;
                if !self.allows(slot, tail, head) {
                    return Err(self.not_allowed(&edge.type_name, tail, head, ""));
                }
                WriteOp::Connect {
                    from: tail,
                    edge: slot,
                    to: head,
                }
            }
            StepKind::Set(assignments) => {
                let mut seen = Vec::new();
                let mut set = Vec::with_capacity(assignments.len());
                for (reference, value) in assignments {
                    let property = self.assignable(reference, &mut seen)?;
                    let term = self.value(value, property.ty, None)?;
                    set.push((property, term));
                }
                WriteOp::Set(set)
            }
            StepKind::Clear(references) => {
                let mut seen = Vec::new();
                let cleared = references
                    .iter()
                    .map(|reference| self.assignable(reference, &mut seen))
                    .collect::<Result<_>>()?;
                WriteOp::Clear(cleared)
            }
            StepKind::Require(predicate) => WriteOp::Require(self.expr(predicate)?),
            StepKind::RemoveNode { alias, with_edges } => {
                let slot = self.element(alias, ElementKind::Node, "`remove node` needs")?;
                self.removed_at.insert(slot, step.span);
                WriteOp::RemoveNode {
                    slot,
                    with_edges: *with_edges,
                }
            }
            StepKind::RemoveEdge(alias) => {
                let slot = self.element(alias, ElementKind::Edge, "`remove edge` needs")?;
                self.removed_at.insert(slot, step.span);
                WriteOp::RemoveEdge { slot }
            }
        })
    }

    fn write(&mut self, write: &Write) -> Result<WritePlan> {
        let mut steps = Vec::with_capacity(write.steps.len());
        for step in &write.steps {
            steps.push(BoundStep {
                op: self.step(step)?,
                span: step.span,
            });
        }
        let columns = self.columns(&write.show)?;
        let first = write.show.first();
        let show = first.map(|f| f.property.alias.span).unwrap_or_default();
        Ok(WritePlan {
            steps,
            columns,
            show,
        })
    }
}
