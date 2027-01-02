//! Reads, done the way RFC-0002 §5.1 describes them: every matching record is
//! built, in order, and then cut to the page.

use std::collections::BTreeMap;

use manjo_core::{Comparator, Operand, Truth, Value, compare, encode_value};
use manjo_mql::ast::Direction;
use manjo_mql::ir::{
    Constant, Expr, Op, Parameter, Property, PropertyUse, ReadPlan, Statement, Term, Variable,
};
use manjo_mql::{Code, Diagnostic, Span, compile, fingerprint};
use sha2::{Digest, Sha256};

use crate::database::{Data, Database, Element, End};
use crate::page::{Column, Continuation, Limits, Page, row_json};

/// The slots filled so far.
type Record = Vec<Option<Element>>;

const PROFILE: &[u8] = b"mql.v0_1";
/// The version byte of a cursor.
const CURSOR: u8 = 1;

pub(crate) fn error(code: Code, span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code,
        span,
        message: message.into(),
        related: Vec::new(),
    }
}

impl Database {
    /// Runs a read document. `None` in `params` is a `null`.
    ///
    /// # Errors
    ///
    /// A diagnostic from the front end, or `budget_exceeded`, or
    /// `invalid_cursor`. No rows are returned with an error.
    pub fn read(
        &self,
        source: &str,
        params: &BTreeMap<String, Option<Value>>,
        limits: Limits,
    ) -> Result<Page, Diagnostic> {
        let bound = compile(source, &self.catalog)?;
        let arguments = bound.arguments(params)?;
        let Statement::Read(plan) = &bound.statement else {
            let message = "writes are not evaluated yet";
            return Err(error(Code::UnsupportedCapability, Span::default(), message));
        };
        let query = Query {
            data: &self.data,
            variables: &bound.variables,
            parameters: &bound.parameters,
            arguments: &arguments,
        };
        query.run(self, source, plan, limits)
    }

    /// How many rows all pages of a read document have together (RFC-0013 §3).
    ///
    /// # Errors
    ///
    /// As for [`Self::read`], and `unsupported_capability` for a cursor.
    pub fn count(
        &self,
        source: &str,
        params: &BTreeMap<String, Option<Value>>,
        limits: Limits,
    ) -> Result<u64, Diagnostic> {
        let bound = compile(source, &self.catalog)?;
        let arguments = bound.arguments(params)?;
        let Statement::Read(plan) = &bound.statement else {
            let message = "a write document is not a read";
            return Err(error(Code::UnsupportedCapability, Span::default(), message));
        };
        if let Some(index) = plan.after {
            let message = "a count takes no cursor";
            let span = bound.parameters[index].span;
            return Err(error(Code::UnsupportedCapability, span, message));
        }
        let query = Query {
            data: &self.data,
            variables: &bound.variables,
            parameters: &bound.parameters,
            arguments: &arguments,
        };
        let limits = Limits {
            examined_edges: limits.counted_edges,
            ..limits
        };
        let (records, _) = query.records(plan, limits)?;
        let mut rows: Vec<Vec<Option<Constant>>> = Vec::new();
        for record in &records {
            let columns = plan.columns.iter();
            let row = columns.map(|column| query.value(record, &column.property));
            let row: Vec<Option<Constant>> = row.collect();
            if !plan.distinct || !rows.iter().any(|kept| same_row(kept, &row)) {
                rows.push(row);
            }
        }
        Ok(rows.len() as u64)
    }
}

/// The data and the document that records are read with.
pub(crate) struct Query<'a> {
    pub data: &'a Data,
    pub variables: &'a [Variable],
    pub parameters: &'a [Parameter],
    pub arguments: &'a [Constant],
}

impl Query<'_> {
    fn run(
        &self,
        database: &Database,
        source: &str,
        plan: &ReadPlan,
        limits: Limits,
    ) -> Result<Page, Diagnostic> {
        // A cursor is checked before any work is done for it.
        let identity = self.identity(database, source, plan);
        let after = match plan.after {
            Some(index) => Some(self.open_cursor(&identity, plan, index)?),
            None => None,
        };
        let (records, examined_edges) = self.records(plan, limits)?;

        let columns: Vec<Column> = plan.columns.iter().map(Column::of).collect();

        let mut rows: Vec<Vec<Option<Constant>>> = Vec::new();
        let mut last = Vec::new();
        let mut has_more = false;
        let mut bytes = 0;
        for record in &records {
            let position = position(record, plan);
            if after.as_ref().is_some_and(|after| position <= *after) {
                continue;
            }
            let row: Vec<Option<Constant>> = plan
                .columns
                .iter()
                .map(|column| self.value(record, &column.property))
                .collect();
            if plan.distinct && rows.iter().any(|kept| same_row(kept, &row)) {
                continue;
            }
            if rows.len() == plan.limit as usize {
                has_more = true;
                break;
            }
            bytes += row_json(&columns, &row).to_string().len();
            if bytes > limits.output_bytes {
                let message = format!(
                    "the rows are over {} bytes; use a smaller `take`",
                    limits.output_bytes
                );
                return Err(error(Code::BudgetExceeded, plan.span, message));
            }
            rows.push(row);
            last = position;
        }

        let continuation = match (has_more, plan.distinct) {
            (false, _) => Continuation::None,
            (true, false) => Continuation::Cursor,
            (true, true) => Continuation::UnsupportedDistinct,
        };
        let cursor = (continuation == Continuation::Cursor).then(|| seal(&identity, &last));
        Ok(Page {
            columns,
            rows,
            has_more,
            cursor,
            continuation,
            examined_edges,
            limit: plan.limit,
            commit_seq: database.commit_seq,
            catalog_epoch: database.epoch,
        })
    }

    /// Every record the clauses give, in default order, and the edges examined.
    /// Starting nodes come in ID order and each expansion in edge ID order, so
    /// no sorting is needed.
    fn records(&self, plan: &ReadPlan, limits: Limits) -> Result<(Vec<Record>, u64), Diagnostic> {
        let variables = &self.variables;
        let too_many = |span| {
            let message = format!("more than {} records; narrow the query", limits.records);
            error(Code::BudgetExceeded, span, message)
        };

        let mut records = Vec::new();
        for (id, node) in &self.data.nodes {
            limits.in_time(plan.span)?;
            if node.type_id != variables[0].type_id {
                continue;
            }
            let mut record = vec![None; variables.len()];
            record[0] = Some(Element::Node(*id));
            records.push(record);
            if records.len() > limits.records {
                return Err(too_many(plan.span));
            }
        }

        let mut examined = 0;
        for op in &plan.ops {
            match op {
                Op::Filter { expr, .. } => {
                    limits.in_time(plan.span)?;
                    records.retain(|record| self.truth(record, expr).is_true());
                }
                Op::Expand {
                    from,
                    edge,
                    to,
                    direction,
                    span,
                } => {
                    let end = match direction {
                        Direction::To => End::Source,
                        Direction::From => End::Destination,
                    };
                    let type_id = variables[*edge].type_id;
                    let mut expanded = Vec::new();
                    for record in &records {
                        let Some(Element::Node(node)) = record[*from] else {
                            continue;
                        };
                        for (edge_id, neighbor) in self.data.neighbors(node, end, type_id) {
                            limits.in_time(*span)?;
                            examined += 1;
                            if examined > limits.examined_edges {
                                let message = format!(
                                    "more than {} edges examined; narrow the query",
                                    limits.examined_edges
                                );
                                return Err(error(Code::BudgetExceeded, *span, message));
                            }
                            let found = self.data.nodes.get(&neighbor);
                            if found.is_none_or(|n| n.type_id != variables[*to].type_id) {
                                continue;
                            }
                            let mut record = record.clone();
                            record[*edge] = Some(Element::Edge(edge_id));
                            record[*to] = Some(Element::Node(neighbor));
                            expanded.push(record);
                            if expanded.len() > limits.records {
                                return Err(too_many(*span));
                            }
                        }
                    }
                    records = expanded;
                }
            }
        }
        Ok((records, examined))
    }

    /// The value of a property in a record, or `None` if it is missing.
    pub(crate) fn value(&self, record: &Record, used: &PropertyUse) -> Option<Constant> {
        let element = record[used.slot]?;
        let text = |s: &str| Constant::Value(Value::String(s.to_owned()));
        let stored = |name: &str| self.data.properties(element)?.get(name);
        match (&used.property, element) {
            (Property::Id, Element::Node(id)) => Some(Constant::Node(id)),
            (Property::Id, Element::Edge(id)) => Some(Constant::Edge(id)),
            (Property::Type, _) => Some(text(&self.variables[used.slot].type_name)),
            (Property::From, Element::Edge(id)) => {
                Some(Constant::Node(self.data.edges.get(&id)?.from))
            }
            (Property::To, Element::Edge(id)) => Some(Constant::Node(self.data.edges.get(&id)?.to)),
            (Property::Stored { name, .. }, _) => stored(name).cloned().map(Constant::Value),
            (Property::From | Property::To, Element::Node(_)) => None,
        }
    }

    fn term(&self, record: &Record, term: &Term) -> Option<Constant> {
        match term {
            Term::Property(used) => self.value(record, used),
            Term::Constant(constant) => Some(constant.clone()),
            Term::Parameter(index) => Some(self.arguments[*index].clone()),
        }
    }

    pub(crate) fn truth(&self, record: &Record, expr: &Expr) -> Truth {
        match expr {
            Expr::Compare {
                left,
                comparator,
                right,
            } => holds(
                *comparator,
                self.value(record, left).as_ref(),
                self.term(record, right).as_ref(),
            ),
            Expr::Present { property, present } => {
                Truth::from(self.value(record, property).is_some() == *present)
            }
            Expr::Not(inner) => !self.truth(record, inner),
            Expr::All(parts) => parts
                .iter()
                .fold(Truth::True, |all, part| all.and(self.truth(record, part))),
            Expr::Any(parts) => parts
                .iter()
                .fold(Truth::False, |any, part| any.or(self.truth(record, part))),
        }
    }

    /// What a cursor must match: the database, the epoch, the profile, the
    /// query, and the other parameters.
    fn identity(&self, database: &Database, source: &str, plan: &ReadPlan) -> Vec<u8> {
        let mut hasher = Sha256::new();
        for (index, (parameter, argument)) in self.parameters.iter().zip(self.arguments).enumerate()
        {
            if Some(index) == plan.after {
                continue;
            }
            let mut bytes = Vec::new();
            match argument {
                Constant::Value(value) => encode_value(value, &mut bytes),
                // Tags that no value uses.
                Constant::Node(id) => {
                    bytes.push(0x10);
                    bytes.extend(id.get().to_be_bytes());
                }
                Constant::Edge(id) => {
                    bytes.push(0x11);
                    bytes.extend(id.get().to_be_bytes());
                }
            }
            hasher.update((parameter.name.len() as u64).to_be_bytes());
            hasher.update(&parameter.name);
            hasher.update((bytes.len() as u64).to_be_bytes());
            hasher.update(&bytes);
        }

        let mut identity = vec![CURSOR];
        identity.extend(database.uuid);
        identity.extend(database.restores.to_be_bytes());
        identity.extend(database.epoch.to_be_bytes());
        identity.extend(PROFILE);
        identity.extend(fingerprint(source));
        identity.extend(hasher.finalize());
        identity
    }

    /// The position a cursor resumes after.
    fn open_cursor(
        &self,
        identity: &[u8],
        plan: &ReadPlan,
        index: usize,
    ) -> Result<Vec<u64>, Diagnostic> {
        let invalid = || {
            let message = "this cursor is not for this query, these parameters, or this database";
            error(Code::InvalidCursor, self.parameters[index].span, message)
        };
        let Constant::Value(Value::String(text)) = &self.arguments[index] else {
            return Err(invalid());
        };
        let bytes = from_hex(text).ok_or_else(invalid)?;
        let (body, checksum) = bytes.split_last_chunk::<32>().ok_or_else(invalid)?;
        if Sha256::digest(body).as_slice() != checksum {
            return Err(invalid());
        }
        let position = body.strip_prefix(identity).ok_or_else(invalid)?;
        let expands = plan
            .ops
            .iter()
            .filter(|op| matches!(op, Op::Expand { .. }))
            .count();
        let (ids, rest) = position.as_chunks::<8>();
        if ids.len() != expands + 1 || !rest.is_empty() {
            return Err(invalid());
        }
        Ok(ids.iter().map(|id| u64::from_be_bytes(*id)).collect())
    }
}

/// The ordering tuple of a record: the root node, then each followed edge.
fn position(record: &Record, plan: &ReadPlan) -> Vec<u64> {
    let id = |slot: usize| match record[slot] {
        Some(Element::Node(id)) => id.get(),
        Some(Element::Edge(id)) => id.get(),
        None => 0,
    };
    let edges = plan.ops.iter().filter_map(|op| match op {
        Op::Expand { edge, .. } => Some(id(*edge)),
        Op::Filter { .. } => None,
    });
    std::iter::once(id(0)).chain(edges).collect()
}

fn operand(constant: &Constant) -> Operand<'_> {
    match constant {
        Constant::Value(value) => Operand::Value(value),
        Constant::Node(id) => Operand::Node(*id),
        Constant::Edge(id) => Operand::Edge(*id),
    }
}

fn holds(comparator: Comparator, left: Option<&Constant>, right: Option<&Constant>) -> Truth {
    compare(comparator, left.map(operand), right.map(operand))
}

/// Equality for `distinct`: `=` says so, or both are missing.
fn same_row(a: &[Option<Constant>], b: &[Option<Constant>]) -> bool {
    a.iter().zip(b).all(|(a, b)| match (a, b) {
        (None, None) => true,
        _ => holds(Comparator::Equal, a.as_ref(), b.as_ref()).is_true(),
    })
}

/// A cursor: the identity, the position, and a checksum of both, in hex. The
/// checksum catches damage; a cursor grants nothing, so it need not be secret.
fn seal(identity: &[u8], position: &[u64]) -> String {
    let mut bytes = identity.to_vec();
    bytes.extend(position.iter().flat_map(|id| id.to_be_bytes()));
    let checksum = Sha256::digest(&bytes);
    bytes.extend(checksum);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if !rest.is_empty() || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}
