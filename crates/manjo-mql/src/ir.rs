//! What a bound document means, with no trace of how it was spelled. Aliases are
//! slots, types are catalog IDs, and every use of a value has a kind.
//!
//! The oracle and the engine both run this.

use manjo_core::{CatalogId, Comparator, EdgeId, NodeId, Value};

use crate::Span;
use crate::ast::{Direction, ElementKind};

/// The kind of an expression, a parameter, or a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    /// `boolean`
    Boolean,
    /// `int`
    Int,
    /// `float`
    Float,
    /// `string`
    String,
    /// `node_id`
    NodeId,
    /// `edge_id`
    EdgeId,
    /// An undeclared property, or a parameter used only beside one.
    Unknown,
}

impl Ty {
    /// The name in signatures and results (RFC-0005).
    pub fn name(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Int => "int",
            Self::Float => "float",
            Self::String => "string",
            Self::NodeId => "node_id",
            Self::EdgeId => "edge_id",
            Self::Unknown => "unknown",
        }
    }
}

/// A node or edge the document works with. Its index is its slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    /// `None` for an edge without an alias, which still orders the results.
    pub name: Option<String>,
    /// A node or an edge.
    pub kind: ElementKind,
    /// Its node type or relationship type.
    pub type_id: CatalogId,
    /// The name of that type, which `_type` returns.
    pub type_name: String,
}

/// What can be read from a variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Property {
    /// `_id`
    Id,
    /// `_type`
    Type,
    /// `_from`, on an edge
    From,
    /// `_to`, on an edge
    To,
    /// A property of the element.
    Stored {
        /// Its name.
        name: String,
        /// Its catalog ID, or `None` if it is undeclared.
        id: Option<CatalogId>,
    },
}

/// One property of one variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyUse {
    /// The variable's slot.
    pub slot: usize,
    /// What is read.
    pub property: Property,
    /// Its kind.
    pub ty: Ty,
    /// Whether it can be missing.
    pub nullable: bool,
}

/// A value fixed before execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Constant {
    /// A scalar.
    Value(Value),
    /// A node ID.
    Node(NodeId),
    /// An edge ID.
    Edge(EdgeId),
}

/// The right side of a comparison, or a value to store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Term {
    /// Read from the current record.
    Property(PropertyUse),
    /// Written in the document.
    Constant(Constant),
    /// The argument at this index.
    Parameter(usize),
}

/// A predicate, true, false, or unknown for each record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    /// A comparison.
    Compare {
        /// The left side.
        left: PropertyUse,
        /// The operator.
        comparator: Comparator,
        /// The right side.
        right: Term,
    },
    /// `is present` or `is missing`.
    Present {
        /// The property tested.
        property: PropertyUse,
        /// True for `present`.
        present: bool,
    },
    /// `not`
    Not(Box<Expr>),
    /// `and`
    All(Vec<Expr>),
    /// `or`
    Any(Vec<Expr>),
}

/// A condition on one edge, which is in slot 0 (RFC-0010).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    /// The edge, which is called `e`.
    pub edge: Variable,
    /// What must be true.
    pub expr: Expr,
}

/// The conditions of one path request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conditions {
    /// In the order given.
    pub all: Vec<Condition>,
    /// The parameters of all of them, in order of first use.
    pub parameters: Vec<Parameter>,
}

/// A clause of a read, after `find`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// `where`
    Filter {
        /// What must be true.
        expr: Expr,
        /// Its predicate.
        span: Span,
    },
    /// `follow`
    Expand {
        /// The bound node to start from.
        from: usize,
        /// The slot the edge fills.
        edge: usize,
        /// The slot the node at the other end fills.
        to: usize,
        /// Which way the stored edge points from `from`.
        direction: Direction,
        /// The clause, for budget errors.
        span: Span,
    },
}

/// One column of a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    /// The output key.
    pub key: String,
    /// What it holds.
    pub property: PropertyUse,
}

/// A read. It starts from every node of the type of slot 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadPlan {
    /// The `find` binding, for budget errors.
    pub span: Span,
    /// The clauses, in order.
    pub ops: Vec<Op>,
    /// Whether equal rows are returned once.
    pub distinct: bool,
    /// The columns.
    pub columns: Vec<Column>,
    /// The columns as written.
    pub show: Span,
    /// The most rows to return.
    pub limit: u32,
    /// What `take` says, if there is one.
    pub take: Option<Span>,
    /// The argument that holds the cursor.
    pub after: Option<usize>,
}

/// What one step of a write does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteOp {
    /// Creates the node of this slot.
    Add {
        /// The new node.
        slot: usize,
    },
    /// Fills a slot with an existing node or edge.
    Match {
        /// The slot.
        slot: usize,
        /// `_id`, or a unique property.
        by: Property,
        /// The value it must hold.
        value: Term,
    },
    /// Creates the edge of slot `edge`.
    Connect {
        /// Its source node.
        from: usize,
        /// The new edge.
        edge: usize,
        /// Its destination node.
        to: usize,
    },
    /// Assigns, left to right.
    Set(Vec<(PropertyUse, Term)>),
    /// Removes properties.
    Clear(Vec<PropertyUse>),
    /// Aborts unless true.
    Require(Expr),
    /// Removes a node.
    RemoveNode {
        /// The node.
        slot: usize,
        /// Whether its edges go too.
        with_edges: bool,
    },
    /// Removes an edge.
    RemoveEdge {
        /// The edge.
        slot: usize,
    },
}

/// One step, with the source it covers, for run-time errors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundStep {
    /// What it does.
    pub op: WriteOp,
    /// Where it was written.
    pub span: Span,
}

/// A write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WritePlan {
    /// The steps, in order.
    pub steps: Vec<BoundStep>,
    /// The columns of its `show`.
    pub columns: Vec<Column>,
    /// Where the first of them is written.
    pub show: Span,
}

/// A read or a write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Statement {
    /// A read.
    Read(ReadPlan),
    /// A write.
    Write(WritePlan),
}

/// A parameter of the document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parameter {
    /// Its name, without `$`.
    pub name: String,
    /// The kind its uses require.
    pub ty: Ty,
    /// Its first use.
    pub span: Span,
}

/// A document checked against a catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bound {
    /// The slots.
    pub variables: Vec<Variable>,
    /// The parameters, in order of first use.
    pub parameters: Vec<Parameter>,
    /// What to do.
    pub statement: Statement,
}
