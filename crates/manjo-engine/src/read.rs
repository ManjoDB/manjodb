//! Read documents (RFC-0002 §5).
//!
//! A read goes depth first: it takes one starting node, follows it to the end, and
//! only then takes the next. Each list it walks is sorted by ID, so the records come
//! in the default order without sorting, and none but the current one is kept.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use manjo_core::{EdgeId, NodeId, Value, encode_ordered, encode_value, value_to_json};
use manjo_graph::layout::{EdgeRecord, NodeRecord};
use manjo_graph::{Element, INDEXED_BYTES, Snapshot};
use manjo_mql::ir::{Bound, Constant, Statement, Term};
use manjo_mql::{Code as Mql, Span, compile};
use manjo_store_redb::Reader;
use serde_json::{Value as Json, json};

use crate::bounds::{Going, Watch, Within, cancelled};
use crate::database::{Database, Options, Parameters};
use crate::error::{Error, Result};
use crate::explain::Meter;
use crate::page::{Column, Continuation, Origin, Page, StoppedBy, row_json};
use crate::plan::{Access, Expand, Plan, index_value, whole};
use crate::value::{Records, Scope, shown};

impl Database {
    /// Runs a read document on the state of the last commit.
    ///
    /// ```
    /// # use manjo_engine::{Database, Error, Value};
    /// # let schema = r#"{"format": 1, "nodeTypes": {"Service": {"properties": {
    /// #     "name": {"kind": "string", "unique": true}}}},
    /// #   "relationshipTypes": {"CALLS": {"endpoints": [{"from": "Service", "to": "Service"}]}}}"#;
    /// # let db = Database::open_in_memory()?;
    /// # db.push(schema, false)?;
    /// db.write("write\n  add a: Service\n  set a.name = \"shop\"\nend", &[].into())?;
    /// let mql = "find s: Service\nwhere s.name = $name\nshow s._id, s.name";
    /// let name = Some(Value::String("shop".into()));
    /// let page = db.query(mql, &[("name".into(), name)].into())?;
    /// assert_eq!(page.rows.len(), 1);
    /// assert_eq!(page.rows[0][1], Some(Value::String("shop".into())));
    /// assert!(!page.has_more);
    /// # Ok::<(), Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Any error of the document, `budget_exceeded`, `deadline_exceeded`,
    /// `invalid_cursor`, `storage_failed`, or `corrupt`. No rows come with an error.
    pub fn query(&self, mql: &str, parameters: &Parameters) -> Result<Page> {
        self.freely().query(mql, parameters)
    }

    /// How many rows all pages of a read document have together (RFC-0013 §3). Gives the
    /// JSON described there.
    ///
    /// # Errors
    ///
    /// Any error of the document, `budget_exceeded`, `deadline_exceeded`,
    /// `storage_failed`, or `corrupt`. There is never a part of the number.
    pub fn count(&self, mql: &str, parameters: &Parameters) -> Result<Json> {
        self.freely().count(mql, parameters)
    }
}

impl Within<'_> {
    /// As [`Database::query`], within the bounds.
    ///
    /// # Errors
    ///
    /// As there, and `cancelled`.
    pub fn query(&self, mql: &str, parameters: &Parameters) -> Result<Page> {
        self.query_measured(mql, parameters, &mut Meter::default())
    }

    pub(crate) fn query_measured(
        &self,
        mql: &str,
        parameters: &Parameters,
        meter: &mut Meter,
    ) -> Result<Page> {
        let snapshot = self
            .db
            .graph
            .read()
            .map_err(|error| Error::from(error).of_read())?;
        let page = query(&snapshot, mql, parameters, self, meter, false);
        page.map(|(page, _)| page).map_err(Error::of_read)
    }

    /// As [`Database::count`], within the bounds.
    ///
    /// # Errors
    ///
    /// As there, and `cancelled`.
    pub fn count(&self, mql: &str, parameters: &Parameters) -> Result<Json> {
        let snapshot = self.db.graph.read();
        let snapshot = snapshot.map_err(|error| Error::from(error).of_read())?;
        let counted = query(
            &snapshot,
            mql,
            parameters,
            self,
            &mut Meter::default(),
            true,
        );
        let (page, count) = counted.map_err(Error::of_read)?;
        let number = |n: u64| value_to_json(&Value::Int(i64::try_from(n).unwrap_or(i64::MAX)));
        Ok(json!({
            "count": number(count.unwrap_or_default()),
            "meta": {
                "commit_seq": number(page.commit_seq),
                "catalog_epoch": number(page.catalog_epoch),
                "examined_edges": number(page.examined_edges),
            },
        }))
    }
}

fn query(
    snapshot: &Snapshot<Reader>,
    mql: &str,
    parameters: &Parameters,
    within: &Within<'_>,
    meter: &mut Meter,
    counting: bool,
) -> Result<(Page, Option<u64>)> {
    let options = &within.db.options;
    let watch = within.watch(options.read_time);
    let catalog = snapshot.catalog();
    let bound = compile(mql, catalog)?;
    let arguments = bound.arguments(parameters)?;
    let Statement::Read(read) = &bound.statement else {
        let message = "a write document is not a read";
        return Err(Error::mql(Mql::UnsupportedCapability, message));
    };
    if let Some(cursor) = read.after.filter(|_| counting) {
        let message = "a count is of all rows, so leave out `after`";
        return Err(Error {
            span: Some(bound.parameters[cursor].span),
            ..Error::mql(Mql::UnsupportedCapability, message)
        });
    }
    let plan = Plan::new(&bound, read, catalog);

    // A cursor is checked before any work is done for it.
    let (database, epoch) = (snapshot.database()?, snapshot.epoch());
    // After a restore, the same commit numbers belong to other commits.
    let history = [database, snapshot.timeline()?];
    let origin = Origin::new(history, epoch, mql, &bound, &arguments, read.after);
    let after = match read.after {
        Some(index) => Some(position(&origin, &plan, &bound, &arguments, index)?),
        None => None,
    };

    let columns = read.columns.iter().map(|column| Column {
        name: column.key.clone(),
        kind: column.property.ty.name(),
        may_be_missing: column.property.nullable,
    });
    let mut run = Run {
        snapshot,
        records: &Cached::new(snapshot),
        plan: &plan,
        bound: &bound,
        arguments: &arguments,
        options,
        most: within.edges(match counting {
            true => options.counted_edges,
            false => options.examined_edges,
        }),
        counted: counting.then_some(0),
        watch,
        after: after.unwrap_or_default(),
        slots: vec![None; bound.variables.len()],
        steps: 0,
        examined: 0,
        columns: columns.collect(),
        rows: Vec::new(),
        seen: HashSet::new(),
        bytes: 0,
        last: Vec::new(),
        stopped_by: None,
        meter,
    };
    let resumes = !run.after.is_empty();
    if let Err(mut error) = run.start(resumes) {
        // It found nothing so far, and can go on.
        if run.stopped_by.is_some() && !read.distinct {
            error.cursor = Some(origin.seal(&run.last).into());
        }
        return Err(error);
    }
    run.meter.stop(run.records.read.get());

    let has_more = run.stopped_by.is_some();
    let continuation = match (has_more, read.distinct) {
        (false, _) => Continuation::None,
        (true, false) => Continuation::Cursor,
        (true, true) => Continuation::UnsupportedDistinct,
    };
    let page = Page {
        cursor: (continuation == Continuation::Cursor).then(|| origin.seal(&run.last)),
        columns: run.columns,
        rows: run.rows,
        has_more,
        stopped_by: run.stopped_by,
        continuation,
        examined_edges: run.examined,
        limit: read.limit,
        commit_seq: snapshot.commit_seq()?,
        catalog_epoch: epoch,
    };
    Ok((page, run.counted))
}

/// The position in the cursor that was sent.
fn position(
    origin: &Origin,
    plan: &Plan<'_>,
    bound: &Bound,
    arguments: &[Constant],
    index: usize,
) -> Result<Vec<u64>> {
    let found = match &arguments[index] {
        Constant::Value(Value::String(cursor)) => origin.open(cursor, plan.stages.len()),
        _ => None,
    };
    found.ok_or_else(|| Error {
        span: Some(bound.parameters[index].span),
        ..Error::mql(
            Mql::InvalidCursor,
            "this cursor is not for this query, these parameters, or this database",
        )
    })
}

/// Records of a snapshot, of which the latest are kept: a query mostly asks for
/// several properties of the same few objects.
struct Cached<'s> {
    snapshot: &'s Snapshot<Reader>,
    nodes: RefCell<Kept<NodeRecord>>,
    edges: RefCell<Kept<EdgeRecord>>,
    /// How many records were read from the store.
    read: Cell<u64>,
}

type Kept<T> = [Option<(u64, Rc<T>)>; 16];

impl<'s> Cached<'s> {
    fn new(snapshot: &'s Snapshot<Reader>) -> Self {
        Self {
            snapshot,
            nodes: RefCell::default(),
            edges: RefCell::default(),
            read: Cell::new(0),
        }
    }

    fn get<T>(
        &self,
        kept: &RefCell<Kept<T>>,
        id: u64,
        read: impl FnOnce() -> manjo_graph::Result<Option<T>>,
    ) -> manjo_graph::Result<Option<Rc<T>>> {
        let mut kept = kept.borrow_mut();
        let place = &mut kept[(id % 16) as usize];
        if let Some((_, record)) = place.as_ref().filter(|(found, _)| *found == id) {
            return Ok(Some(Rc::clone(record)));
        }
        self.read.set(self.read.get() + 1);
        let record = read()?.map(Rc::new);
        if let Some(record) = &record {
            *place = Some((id, Rc::clone(record)));
        }
        Ok(record)
    }
}

impl Records for Cached<'_> {
    fn node(&self, id: NodeId) -> manjo_graph::Result<Option<Rc<NodeRecord>>> {
        self.get(&self.nodes, id.get(), || self.snapshot.node(id))
    }

    fn edge(&self, id: EdgeId) -> manjo_graph::Result<Option<Rc<EdgeRecord>>> {
        self.get(&self.edges, id.get(), || self.snapshot.edge(id))
    }
}

/// Whether to look for more records.
type GoOn = bool;

/// A read on its way.
struct Run<'r> {
    snapshot: &'r Snapshot<Reader>,
    records: &'r Cached<'r>,
    plan: &'r Plan<'r>,
    bound: &'r Bound,
    arguments: &'r [Constant],
    options: &'r Options,
    /// How many edges it may look at.
    most: u64,
    watch: Watch,
    /// The position of the last record of the page before, or nothing.
    after: Vec<u64>,
    /// The current record.
    slots: Vec<Option<Element>>,
    steps: u64,
    examined: u64,
    columns: Vec<Column>,
    rows: Vec<Vec<Option<Value>>>,
    /// The rows of `distinct`, in a form in which equal rows are the same.
    seen: HashSet<Vec<u8>>,
    bytes: usize,
    /// The position of the last row, or where the page stopped.
    last: Vec<u64>,
    /// Why it ended before the last row.
    stopped_by: Option<StoppedBy>,
    /// How many rows there were, if that is all that was asked for.
    counted: Option<u64>,
    meter: &'r mut Meter,
}

impl Run<'_> {
    fn error(&self, code: Mql, span: Span, message: impl Into<String>) -> Error {
        Error {
            span: Some(span),
            ..Error::mql(code, message)
        }
    }

    /// Asks the clock now and then, because it takes longer than most steps. It does not
    /// ask at first, so that every page gets farther than its cursor, however late it is.
    /// Says whether the page has to end here. An error, if nobody wants it any more.
    fn is_late(&mut self) -> Result<bool> {
        self.steps += 1;
        if !self.steps.is_multiple_of(32) {
            return Ok(false);
        }
        match self.watch.look() {
            Going::On => Ok(false),
            Going::Late => Ok(true),
            Going::Stopped => Err(cancelled()),
        }
    }

    /// The IDs of the starting node and of the edges, as far as stage `at`.
    fn ids(&self, at: usize) -> Vec<u64> {
        let edges = self.plan.stages.iter();
        let edges = edges.filter_map(|stage| stage.expand.as_ref());
        let filled = std::iter::once(0).chain(edges.map(|expand| expand.edge));
        let ids = filled.take(at).map(|slot| match self.slots[slot] {
            Some(Element::Node(id)) => id.get(),
            Some(Element::Edge(id)) => id.get(),
            None => unreachable!("every stage before has filled its slots"),
        });
        ids.collect()
    }

    /// Ends the page at a limit (RFC-0011 §4). Stage `at` has done everything up to the
    /// node or edge `done`, or nothing yet. A page that goes on does not stop before it is
    /// past its cursor: no limit is reached by then. With rows this is a page like others, and
    /// without any it must not look like an end.
    fn stop(&mut self, why: StoppedBy, span: Span, at: usize, done: Option<u64>) -> Result<GoOn> {
        if let Some(counted) = self.counted {
            let so_far = format!("counted {counted} rows so far");
            let (code, message) = match why {
                StoppedBy::Time => (
                    Mql::DeadlineExceeded,
                    format!("the count takes too long; {so_far}"),
                ),
                _ => (
                    Mql::BudgetExceeded,
                    format!("the count looked at {} edges; {so_far}", self.examined),
                ),
            };
            return Err(self.error(code, span, message));
        }
        let stages = self.plan.stages.len();
        let mut position = self.ids(at);
        match done {
            Some(done) => {
                position.push(done);
                position.resize(stages, EdgeId::LAST.get());
            }
            None => position.resize(stages, 0),
        }
        self.last = position;
        self.stopped_by = Some(why);
        let distinct = self.plan.read.distinct;
        if !distinct && !self.rows.is_empty() {
            return Ok(false);
        }
        let on = "go on with the cursor, or narrow the query";
        let (code, message) = match why {
            StoppedBy::Time if distinct => {
                (Mql::DeadlineExceeded, "the read takes too long".to_owned())
            }
            StoppedBy::Time => {
                let message = format!("nothing found in the time for one page; {on}");
                (Mql::DeadlineExceeded, message)
            }
            _ => {
                let message = format!("nothing found in {} edges; {on}", self.examined);
                (Mql::BudgetExceeded, message)
            }
        };
        Err(self.error(code, span, message))
    }

    /// Says which operator works from now on.
    fn enter(&mut self, op: usize) {
        self.meter.enter(op, self.records.read.get());
    }

    fn constant(&self, term: &Term) -> Constant {
        match term {
            Term::Constant(constant) => constant.clone(),
            Term::Parameter(index) => self.arguments[*index].clone(),
            Term::Property(_) => unreachable!("the planner seeks only by constants"),
        }
    }

    /// Goes through the starting nodes. `resumes` says that all before the cursor is
    /// to be skipped.
    fn start(&mut self, resumes: bool) -> Result<GoOn> {
        self.enter(0);
        let (snapshot, plan) = (self.snapshot, self.plan);
        let from = match resumes {
            true => NodeId::new(self.after[0]),
            false => None,
        };
        let type_id = self.bound.variables[0].type_id;
        match &plan.access {
            Access::IdSeek(id) => {
                let Constant::Node(id) = self.constant(id) else {
                    unreachable!("the binder makes it an ID")
                };
                let node = self.records.node(id)?;
                let fits = node.is_some_and(|node| node.type_id == type_id);
                match fits && Some(id) >= from {
                    true => self.root(id, None, resumes),
                    false => Ok(true),
                }
            }
            Access::ValueSeek {
                property,
                kind,
                value,
                ..
            } => {
                let value = shown(self.constant(value));
                let Some(value) = index_value(*kind, &value) else {
                    return Ok(true);
                };
                let mut ordered = Vec::new();
                encode_ordered(&value, &mut ordered);
                // No node can hold it.
                if ordered.len() > INDEXED_BYTES {
                    return Ok(true);
                }
                self.roots(snapshot.holders_from(*property, &value, from)?, resumes)
            }
            Access::TypeScan => self.roots(snapshot.members_from(type_id, from)?, resumes),
        }
    }

    fn roots(
        &mut self,
        nodes: impl Iterator<Item = manjo_graph::Result<NodeId>>,
        resumes: bool,
    ) -> Result<GoOn> {
        let mut done = None;
        for node in nodes {
            let node = node?;
            if !self.root(node, done, resumes)? {
                return Ok(false);
            }
            done = Some(node.get());
            self.enter(0);
        }
        Ok(true)
    }

    /// Takes a starting node. `done` is the one before it, if this page had one.
    fn root(&mut self, id: NodeId, done: Option<u64>, resumes: bool) -> Result<GoOn> {
        if self.is_late()? {
            return self.stop(StoppedBy::Time, self.plan.read.span, 0, done);
        }
        self.slots[0] = Some(Element::Node(id));
        self.meter.row(0);
        self.filled(0, resumes && id.get() == self.after[0])
    }

    fn scope(&self) -> Scope<'_, Cached<'_>> {
        Scope {
            records: self.records,
            variables: &self.bound.variables,
            arguments: self.arguments,
            slots: &self.slots,
        }
    }

    /// Goes on after stage `at` has filled its slots. `edge` says that the record is
    /// so far the same as the one in the cursor.
    fn filled(&mut self, at: usize, same: bool) -> Result<GoOn> {
        let plan = self.plan;
        for filter in &plan.stages[at].filters {
            self.enter(filter.op);
            let scope = self.scope();
            for part in &filter.parts {
                if !scope.truth(part)?.is_true() {
                    return Ok(true);
                }
            }
            self.meter.row(filter.op);
        }
        match plan
            .stages
            .get(at + 1)
            .and_then(|stage| stage.expand.as_ref())
        {
            Some(expand) => self.expand(expand, at + 1, same),
            // The last record of the page before.
            None if same => Ok(true),
            None => self.found(),
        }
    }

    fn expand(&mut self, expand: &Expand, at: usize, same: bool) -> Result<GoOn> {
        let op = self.plan.stages[at].op;
        self.enter(op);
        let Some(Element::Node(node)) = self.slots[expand.from] else {
            unreachable!("a `follow` starts from a node bound before")
        };
        let from = match same {
            true => EdgeId::new(self.after[at]),
            false => None,
        };
        let (direction, type_id) = (expand.direction, expand.type_id);
        let snapshot = self.snapshot;
        // With `distinct` there is no going on, so a hub is refused before it is read.
        let left = self.most - self.examined;
        let most = left.saturating_mul(10);
        let edges = match self.plan.read.distinct {
            true => snapshot.degree_from(node, direction, type_id, from, most)?,
            false => 0,
        };
        if edges > left {
            let more = if edges > most { "more than " } else { "" };
            let edges = edges.min(most);
            let message = format!(
                "node {node} has {more}{edges} such edges, and this read may look at {left} more of its {}; narrow the query",
                self.most
            );
            return Err(self.error(Mql::BudgetExceeded, expand.span, message));
        }
        let mut done = None;
        for end in snapshot.neighbors_from(node, direction, type_id, from)? {
            self.enter(op);
            let (edge, neighbor) = end?;
            if self.is_late()? {
                return self.stop(StoppedBy::Time, expand.span, at, done);
            }
            // The edge in the cursor is only read again to find the place.
            if from != Some(edge) {
                if self.examined == self.most {
                    return self.stop(StoppedBy::ExaminedEdges, expand.span, at, done);
                }
                self.examined += 1;
                self.meter.edge(op);
            }
            // Whatever comes of it, the page can only stop behind it from here on.
            done = Some(edge.get());
            if !expand.sure {
                let found = self.records.node(neighbor)?;
                let found = found.ok_or_else(|| {
                    let message = format!("edge {edge} ends at node {neighbor}, which is gone");
                    manjo_graph::Error::Corrupt(message)
                })?;
                if found.type_id != expand.to_type {
                    continue;
                }
            }
            self.slots[expand.edge] = Some(Element::Edge(edge));
            self.slots[expand.to] = Some(Element::Node(neighbor));
            self.meter.row(op);
            if !self.filled(at, from == Some(edge))? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Takes the current record into the page.
    fn found(&mut self) -> Result<GoOn> {
        let (read, project) = (self.plan.read, self.plan.project);
        self.enter(project);
        if let Some(counted) = self.counted.as_mut().filter(|_| !read.distinct) {
            *counted += 1;
            return Ok(true);
        }
        let scope = self.scope();
        let cells = read.columns.iter();
        let cells = cells.map(|column| Ok(scope.value(&column.property)?.map(shown)));
        let row = cells.collect::<Result<Vec<Option<Value>>>>()?;
        self.meter.row(project);
        if read.distinct {
            self.enter(project + 1);
            let form = same_form(&row);
            let bytes = form.len();
            if !self.seen.insert(form) {
                return Ok(true);
            }
            self.meter.row(project + 1);
            if let Some(counted) = &mut self.counted {
                *counted += 1;
                // It has to remember each row, to know it again.
                self.bytes += bytes;
                return match self.bytes <= self.options.output_bytes {
                    true => Ok(true),
                    false => {
                        let message = "too many different rows to count; narrow the query";
                        Err(self.error(Mql::BudgetExceeded, read.show, message))
                    }
                };
            }
        }
        let limit = project + 1 + usize::from(read.distinct);
        self.enter(limit);
        if self.rows.len() == read.limit as usize {
            self.stopped_by = Some(StoppedBy::Take);
            return Ok(false);
        }
        self.bytes += row_json(&self.columns, &row).to_string().len();
        if self.bytes > self.options.output_bytes {
            let most = self.options.output_bytes;
            let message = format!("the rows take more than {most} bytes; use a smaller `take`");
            let span = read.take.unwrap_or(read.show);
            return Err(self.error(Mql::BudgetExceeded, span, message));
        }
        self.rows.push(row);
        self.meter.row(limit);
        self.last = self.ids(self.plan.stages.len());
        Ok(true)
    }
}

/// Bytes that are the same for two rows that `distinct` takes for equal: `=` says so
/// for each value, or both are missing.
fn same_form(row: &[Option<Value>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for value in row {
        match value {
            Some(value) => encode_value(&whole(value), &mut bytes),
            // A tag that no value uses.
            None => bytes.push(0),
        }
    }
    bytes
}
