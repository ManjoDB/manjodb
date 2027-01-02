//! How a document runs, without running it, and what each part of it did (plan §9.6).
//!
//! What is not known is absent, and never zero. No statistics are stored, so there is
//! no estimate of how many edges a `follow` meets; and memory, single property reads,
//! and calls of the store are not measured.

use std::fmt::{self, Write as _};
use std::time::{Duration, Instant};

use manjo_core::{Catalog, CatalogId, Comparator, value_to_json};
use manjo_graph::layout::Direction;
use manjo_mql::ir::{
    Bound, Constant, Expr, Property, PropertyUse, ReadPlan, Statement, Term, WriteOp, WritePlan,
};
use manjo_mql::{Span, compile, position};
use serde_json::{Value as Json, json};

use crate::database::{Database, Options, Parameters};
use crate::error::{Error, Result};
use crate::page::Page;
use crate::plan::{Access, Plan};
use crate::receipt::Receipt;

/// One part of a plan. The parts run in order, each on what the one before gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operator {
    /// What it does, such as `IndexSeek`.
    pub name: &'static str,
    /// With what, in words close to the document.
    pub detail: String,
    /// The objects of the schema that it uses: name and ID.
    pub uses: Vec<(String, CatalogId)>,
    /// The clause it comes from.
    pub span: Span,
    /// The line of that clause, from 1.
    pub line: usize,
    /// What it did. `None` if it did not run.
    pub counted: Option<Counted>,
}

/// What one operator did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counted {
    /// Rows that came in. `None` for one that starts them, and in a write.
    pub rows_in: Option<u64>,
    /// Rows that went out. `None` in a write.
    pub rows_out: Option<u64>,
    /// Edges looked at. `None` for all but `Expand`.
    pub examined_edges: Option<u64>,
    /// Nodes and edges read from the store. `None` in a write.
    pub records_read: Option<u64>,
    /// Time spent in it, and not in the others.
    pub time: Duration,
}

/// How a document runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Explanation {
    /// The epoch of the schema that it was planned for.
    pub catalog_epoch: u64,
    /// The parts, in order.
    pub operators: Vec<Operator>,
    /// The kinds of its parameters and columns.
    pub signature: Json,
    /// The limits it runs under, by name.
    pub budgets: Vec<(&'static str, u64)>,
}

/// A document that was run and measured.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    /// The plan, with what each part did.
    pub explanation: Explanation,
    /// The result.
    pub result: Profiled,
}

/// What came of a profiled document.
#[derive(Clone, Debug, PartialEq)]
pub enum Profiled {
    /// The rows of a read.
    Page(Page),
    /// The receipt of a write. Unless it was asked to commit, a dry run.
    Receipt(Receipt),
}

/// Counts what operators do. Without a clock it only counts rows, which costs nothing
/// worth mentioning.
#[derive(Debug, Default)]
pub(crate) struct Meter {
    parts: Vec<Part>,
    /// Which one works, and since when, if time is measured.
    now: Option<(usize, Instant)>,
    timed: bool,
    records: u64,
}

#[derive(Clone, Copy, Debug, Default)]
struct Part {
    rows: u64,
    edges: u64,
    records: u64,
    time: Duration,
}

impl Meter {
    fn with_clock(parts: usize) -> Self {
        Self {
            parts: vec![Part::default(); parts],
            timed: true,
            ..Self::default()
        }
    }

    /// Says which operator works from now on. `records` is how many were read so far,
    /// by all of them.
    pub fn enter(&mut self, op: usize, records: u64) {
        if self.timed {
            self.stop(records);
            self.now = Some((op, Instant::now()));
        }
    }

    /// Says that none does.
    pub fn stop(&mut self, records: u64) {
        if let Some((op, since)) = self.now.take() {
            self.parts[op].time += since.elapsed();
            self.parts[op].records += records - self.records;
            self.records = records;
        }
    }

    pub fn row(&mut self, op: usize) {
        if self.timed {
            self.parts[op].rows += 1;
        }
    }

    pub fn edge(&mut self, op: usize) {
        if self.timed {
            self.parts[op].edges += 1;
        }
    }
}

impl Database {
    /// Plans a document without running it. A write is planned too, and not run.
    ///
    /// # Errors
    ///
    /// Any error that the document has without its parameters.
    pub fn explain(&self, mql: &str) -> Result<Explanation> {
        let read = self
            .graph
            .read()
            .map_err(|error| Error::from(error).of_read())?;
        let bound = compile(mql, read.catalog()).map_err(|found| Error::from(found).of_read())?;
        let words = Words {
            mql,
            bound: &bound,
            catalog: read.catalog(),
        };
        let operators = match &bound.statement {
            Statement::Read(plan) => words.read(plan),
            Statement::Write(plan) => words.write(plan),
        };
        Ok(Explanation {
            catalog_epoch: read.epoch(),
            operators,
            signature: bound.signature(),
            budgets: budgets(&bound.statement, &self.options),
        })
    }

    /// Runs a document and measures its parts. A write is a dry run:
    /// [`Database::profile_and_commit`] keeps what it does.
    ///
    /// # Errors
    ///
    /// As for [`Database::query`] or [`Database::dry_run`].
    pub fn profile(&self, mql: &str, parameters: &Parameters) -> Result<Profile> {
        self.measure(mql, parameters, false)
    }

    /// The same, but a write commits.
    ///
    /// # Errors
    ///
    /// As for [`Database::query`] or [`Database::write`].
    pub fn profile_and_commit(&self, mql: &str, parameters: &Parameters) -> Result<Profile> {
        self.measure(mql, parameters, true)
    }

    fn measure(&self, mql: &str, parameters: &Parameters, commit: bool) -> Result<Profile> {
        let mut explanation = self.explain(mql)?;
        let reads = explanation.signature["statement"] == "read";
        let mut meter = Meter::with_clock(explanation.operators.len());
        let result = match (reads, commit) {
            (true, _) => Profiled::Page(self.freely().query_measured(mql, parameters, &mut meter)?),
            (false, false) => Profiled::Receipt(
                self.freely()
                    .dry_run_measured(mql, parameters, &mut meter)?,
            ),
            (false, true) => {
                let id = self.request_id()?;
                Profiled::Receipt(self.freely().write_with(id, mql, parameters, &mut meter)?)
            }
        };
        let mut rows_in = None;
        for (operator, part) in explanation.operators.iter_mut().zip(&meter.parts) {
            operator.counted = Some(Counted {
                rows_in,
                rows_out: reads.then_some(part.rows),
                examined_edges: (operator.name == "Expand").then_some(part.edges),
                records_read: reads.then_some(part.records),
                time: part.time,
            });
            rows_in = reads.then_some(part.rows);
        }
        Ok(Profile {
            explanation,
            result,
        })
    }
}

fn budgets(statement: &Statement, options: &Options) -> Vec<(&'static str, u64)> {
    let millis = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
    match statement {
        Statement::Read(read) => vec![
            ("time_ms", millis(options.read_time)),
            ("examined_edges", options.examined_edges),
            ("rows", read.limit.into()),
            ("output_bytes", options.output_bytes as u64),
        ],
        Statement::Write(_) => vec![
            ("wait_ms", millis(options.writer_wait)),
            ("time_ms", millis(options.write_time)),
            ("changed_objects", options.changed_objects as u64),
        ],
    }
}

/// Puts a bound document into words.
struct Words<'a> {
    mql: &'a str,
    bound: &'a Bound,
    catalog: &'a Catalog,
}

impl Words<'_> {
    fn operator(&self, name: &'static str, detail: String, span: Span) -> Operator {
        Operator {
            name,
            detail,
            uses: Vec::new(),
            span,
            line: position(self.mql, span.start).0,
            counted: None,
        }
    }

    fn alias(&self, slot: usize) -> &str {
        self.bound.variables[slot].name.as_deref().unwrap_or("_")
    }

    /// `alias: Type`
    fn binding(&self, slot: usize) -> String {
        let variable = &self.bound.variables[slot];
        match &variable.name {
            Some(name) => format!("{name}: {}", quoted(&variable.type_name)),
            None => quoted(&variable.type_name),
        }
    }

    fn type_of(&self, slot: usize) -> (String, CatalogId) {
        let variable = &self.bound.variables[slot];
        (variable.type_name.clone(), variable.type_id)
    }

    fn read(&self, read: &ReadPlan) -> Vec<Operator> {
        let plan = Plan::new(self.bound, read, self.catalog);
        let root = self.binding(0);
        let mut uses = vec![self.type_of(0)];
        let (name, detail) = match &plan.access {
            Access::IdSeek(id) => ("IdSeek", format!("{root} by _id = {}", self.term(id))),
            Access::ValueSeek {
                property,
                name,
                unique,
                value,
                ..
            } => {
                uses.push((format!("{}.{name}", uses[0].0), *property));
                let seek = if *unique { "UniqueSeek" } else { "IndexSeek" };
                let detail = format!("{root} by {} = {}", quoted(name), self.term(value));
                (seek, detail)
            }
            Access::TypeScan => ("TypeScan", root),
        };
        let mut operators = vec![Operator {
            uses,
            ..self.operator(name, detail, plan.access_span)
        }];
        for stage in &plan.stages {
            if let Some(expand) = &stage.expand {
                let (from, edge) = (self.alias(expand.from), self.binding(expand.edge));
                let to = self.binding(expand.to);
                let detail = match expand.direction {
                    Direction::Out => format!("{from} -> {edge} -> {to}"),
                    Direction::In => format!("{from} <- {edge} <- {to}"),
                };
                operators.push(Operator {
                    uses: vec![self.type_of(expand.edge), self.type_of(expand.to)],
                    ..self.operator("Expand", detail, expand.span)
                });
            }
            for filter in &stage.filters {
                let several = filter.parts.len() > 1;
                let parts = filter.parts.iter().map(|part| self.expr(part, several));
                let detail = parts.collect::<Vec<_>>().join(" and ");
                operators.push(self.operator("Filter", detail, filter.span));
            }
        }
        let keys = read.columns.iter().map(|column| {
            let shown = self.property(&column.property);
            format!("{shown} as {}", column.key)
        });
        let keys = keys.collect::<Vec<_>>().join(", ");
        operators.push(self.operator("Project", keys, read.show));
        if read.distinct {
            operators.push(self.operator("Distinct", String::new(), read.show));
        }
        let mut detail = read.limit.to_string();
        if let Some(after) = read.after {
            let _ = write!(detail, " after ${}", self.bound.parameters[after].name);
        }
        let span = read.take.unwrap_or(read.show);
        operators.push(self.operator("Limit", detail, span));
        operators
    }

    fn write(&self, write: &WritePlan) -> Vec<Operator> {
        let mut operators = Vec::with_capacity(write.steps.len() + 2);
        for step in &write.steps {
            let (name, slots): (_, Vec<usize>) = match &step.op {
                WriteOp::Add { slot } => ("AddNode", vec![*slot]),
                WriteOp::Connect { edge, .. } => ("AddEdge", vec![*edge]),
                WriteOp::Match { slot, by, .. } => match by {
                    Property::Id => ("IdSeek", vec![*slot]),
                    _ => ("UniqueSeek", vec![*slot]),
                },
                WriteOp::Set(_) => ("Set", Vec::new()),
                WriteOp::Clear(_) => ("Clear", Vec::new()),
                WriteOp::Require(_) => ("Require", Vec::new()),
                WriteOp::RemoveNode { slot, .. } => ("RemoveNode", vec![*slot]),
                WriteOp::RemoveEdge { slot } => ("RemoveEdge", vec![*slot]),
            };
            let detail = match &step.op {
                WriteOp::Add { slot } => self.binding(*slot),
                WriteOp::Connect { from, edge, to } => format!(
                    "{} -> {} -> {}",
                    self.alias(*from),
                    self.binding(*edge),
                    self.alias(*to)
                ),
                WriteOp::Match { slot, by, value } => {
                    let (by, value) = (property_name(by), self.term(value));
                    format!("{} by {by} = {value}", self.binding(*slot))
                }
                WriteOp::Set(all) => {
                    let all = all.iter().map(|(property, value)| {
                        format!("{} = {}", self.property(property), self.term(value))
                    });
                    all.collect::<Vec<_>>().join(", ")
                }
                WriteOp::Clear(all) => {
                    let all = all.iter().map(|property| self.property(property));
                    all.collect::<Vec<_>>().join(", ")
                }
                WriteOp::Require(expr) => self.expr(expr, false),
                WriteOp::RemoveNode { slot, with_edges } => {
                    let edges = if *with_edges { " with edges" } else { "" };
                    format!("{}{edges}", self.alias(*slot))
                }
                WriteOp::RemoveEdge { slot } => self.alias(*slot).to_owned(),
            };
            let uses = slots.into_iter().map(|slot| self.type_of(slot));
            operators.push(Operator {
                uses: uses.collect(),
                ..self.operator(name, detail, step.span)
            });
        }
        let end = write.steps.last().map_or(Span::default(), |step| step.span);
        let detail = "required and unique values".to_owned();
        operators.push(self.operator("Check", detail, end));
        if !write.columns.is_empty() {
            let keys = write.columns.iter().map(|column| {
                let shown = self.property(&column.property);
                format!("{shown} as {}", column.key)
            });
            let keys = keys.collect::<Vec<_>>().join(", ");
            operators.push(self.operator("Project", keys, write.show));
        }
        operators
    }

    fn property(&self, used: &PropertyUse) -> String {
        format!(
            "{}.{}",
            self.alias(used.slot),
            property_name(&used.property)
        )
    }

    fn term(&self, term: &Term) -> String {
        match term {
            Term::Property(used) => self.property(used),
            Term::Parameter(index) => format!("${}", self.bound.parameters[*index].name),
            Term::Constant(Constant::Value(value)) => match value {
                manjo_core::Value::Float(float) => format!("{:?}", float.get()),
                value => value_to_json(value).to_string(),
            },
            Term::Constant(Constant::Node(id)) => format!("\"{id}\""),
            Term::Constant(Constant::Edge(id)) => format!("\"{id}\""),
        }
    }

    /// A predicate. `inner` asks for parentheses where others stand beside it.
    fn expr(&self, expr: &Expr, inner: bool) -> String {
        let join = |parts: &[Expr], word: &str| {
            let parts = parts.iter().map(|part| self.expr(part, true));
            let joined = parts.collect::<Vec<_>>().join(word);
            if inner { format!("({joined})") } else { joined }
        };
        match expr {
            Expr::Compare {
                left,
                comparator,
                right,
            } => {
                let sign = match comparator {
                    Comparator::Equal => "=",
                    Comparator::NotEqual => "!=",
                    Comparator::Less => "<",
                    Comparator::LessOrEqual => "<=",
                    Comparator::Greater => ">",
                    Comparator::GreaterOrEqual => ">=",
                };
                format!("{} {sign} {}", self.property(left), self.term(right))
            }
            Expr::Present { property, present } => {
                let word = if *present { "present" } else { "missing" };
                format!("{} is {word}", self.property(property))
            }
            Expr::Not(expr) => format!("not {}", self.expr(expr, true)),
            Expr::All(parts) => join(parts, " and "),
            Expr::Any(parts) => join(parts, " or "),
        }
    }
}

fn property_name(property: &Property) -> String {
    match property {
        Property::Id => "_id".to_owned(),
        Property::Type => "_type".to_owned(),
        Property::From => "_from".to_owned(),
        Property::To => "_to".to_owned(),
        Property::Stored { name, .. } => quoted(name),
    }
}

/// A name as a document writes it.
fn quoted(name: &str) -> String {
    let mut chars = name.chars();
    let plain = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    match plain {
        true => name.to_owned(),
        false => format!("`{}`", name.replace('`', "``")),
    }
}

impl Counted {
    fn to_json(self) -> Json {
        let mut body = json!({"time_us": self.time.as_micros() as u64});
        let counts = [
            ("rows_in", self.rows_in),
            ("rows_out", self.rows_out),
            ("examined_edges", self.examined_edges),
            ("records_read", self.records_read),
        ];
        for (name, count) in counts {
            if let Some(count) = count {
                body[name] = json!(count);
            }
        }
        body
    }
}

impl Explanation {
    /// The same as JSON.
    pub fn to_json(&self) -> Json {
        let operators = self.operators.iter().map(|operator| {
            let uses = operator.uses.iter();
            let uses = uses.map(|(name, id)| json!({"name": name, "id": id.get()}));
            let mut body = json!({
                "operator": operator.name,
                "detail": operator.detail,
                "uses": uses.collect::<Vec<_>>(),
                "line": operator.line,
                "span": [operator.span.start, operator.span.end],
            });
            if let Some(counted) = operator.counted {
                body["counted"] = counted.to_json();
            }
            body
        });
        let budgets = self.budgets.iter();
        let budgets = budgets.map(|(name, most)| ((*name).to_owned(), json!(most)));
        json!({
            "catalog_epoch": self.catalog_epoch,
            "operators": operators.collect::<Vec<_>>(),
            "signature": self.signature,
            "budgets": Json::Object(budgets.collect()),
        })
    }
}

/// One line for each operator, with its line in the document.
impl Profile {
    /// As JSON: the plan with what was counted, and under `result` the body that the
    /// document gives without being measured.
    pub fn to_json(&self) -> Json {
        let mut body = self.explanation.to_json();
        body["result"] = match &self.result {
            Profiled::Page(page) => page.to_json(),
            Profiled::Receipt(receipt) => receipt.to_json(),
        };
        body
    }
}

impl fmt::Display for Explanation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let statement = self.signature["statement"].as_str().unwrap_or("?");
        writeln!(f, "{statement}, schema epoch {}", self.catalog_epoch)?;
        for operator in &self.operators {
            let Operator { name, detail, .. } = operator;
            let line = format!("  line {:<3} {name:<11} {detail}", operator.line);
            f.write_str(line.trim_end())?;
            if !operator.uses.is_empty() {
                let uses = operator.uses.iter();
                let uses = uses.map(|(name, id)| format!("{name} #{}", id.get()));
                write!(f, "  [{}]", uses.collect::<Vec<_>>().join(", "))?;
            }
            if let Some(counted) = operator.counted {
                let counts = [
                    ("in", counted.rows_in),
                    ("out", counted.rows_out),
                    ("edges", counted.examined_edges),
                    ("records", counted.records_read),
                ];
                write!(f, "  ({:?}", counted.time)?;
                for (name, count) in counts {
                    if let Some(count) = count {
                        write!(f, ", {name} {count}")?;
                    }
                }
                write!(f, ")")?;
            }
            writeln!(f)?;
        }
        for (what, list) in [("parameters", "parameters"), ("columns", "columns")] {
            let list = self.signature[list].as_array().into_iter().flatten();
            let list: Vec<String> = list
                .map(|entry| {
                    let text = |key: &str| entry[key].as_str().unwrap_or("?").to_owned();
                    let missing = entry["may_be_missing"] == true;
                    let missing = if missing { " or missing" } else { "" };
                    format!("{} {}{missing}", text("name"), text("kind"))
                })
                .collect();
            if !list.is_empty() {
                writeln!(f, "  {what}: {}", list.join(", "))?;
            }
        }
        let budgets = self.budgets.iter();
        let budgets = budgets.map(|(name, most)| format!("{name} {most}"));
        writeln!(f, "  budgets: {}", budgets.collect::<Vec<_>>().join(", "))
    }
}
