//! The syntax tree. It records what was written; the binder gives it meaning.

use manjo_core::{Comparator, Value};

use crate::Span;

/// A name as written, without backticks or `$`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    /// The name.
    pub text: String,
    /// Where it was written.
    pub span: Span,
}

/// `alias: TypeName`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    /// The name the document uses from here on.
    pub alias: Name,
    /// The node or relationship type.
    pub type_name: Name,
}

/// `alias.property`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyRef {
    /// The binding.
    pub alias: Name,
    /// The property, or `_id`, `_type`, `_from`, or `_to`.
    pub property: Name,
}

/// A literal or a parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueExpr {
    /// Written in the document.
    Literal(Value, Span),
    /// Sent beside it.
    Parameter(Name),
}

/// The right side of a comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operand {
    /// A literal or parameter.
    Value(ValueExpr),
    /// Another property.
    Property(PropertyRef),
}

/// What `where` and `require` test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Predicate {
    /// `a.p < value`
    Compare {
        /// The property on the left.
        left: PropertyRef,
        /// The operator.
        comparator: Comparator,
        /// What it is compared with.
        right: Operand,
        /// The whole comparison.
        span: Span,
    },
    /// `a.p is present` or `a.p is missing`
    Presence {
        /// The property tested.
        property: PropertyRef,
        /// True for `present`.
        present: bool,
        /// The whole test.
        span: Span,
    },
    /// `not …`
    Not(Box<Predicate>),
    /// Two or more joined by `and`.
    All(Vec<Predicate>),
    /// Two or more joined by `or`.
    Any(Vec<Predicate>),
}

impl Predicate {
    /// From its first comparison or test to its last.
    pub fn span(&self) -> Span {
        match self {
            Self::Compare { span, .. } | Self::Presence { span, .. } => *span,
            Self::Not(inner) => inner.span(),
            Self::All(parts) | Self::Any(parts) => Span {
                start: parts.first().map_or(0, |part| part.span().start),
                end: parts.last().map_or(0, |part| part.span().end),
            },
        }
    }
}

/// The direction word of a `follow`, read from its source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// The stored edge leaves the source.
    To,
    /// The stored edge arrives at the source.
    From,
}

/// `follow source through [edge:] Type to|from target`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Follow {
    /// The node binding it starts from.
    pub source: Name,
    /// The name of the edge, if it has one.
    pub edge_alias: Option<Name>,
    /// The relationship type.
    pub edge_type: Name,
    /// Which way the edge points.
    pub direction: Direction,
    /// The node it reaches.
    pub target: Binding,
}

/// A clause between `find` and `show`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clause {
    /// `where`
    Where(Predicate),
    /// `follow`
    Follow(Follow),
}

/// One column of `show`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// What it shows.
    pub property: PropertyRef,
    /// The name after `as`.
    pub rename: Option<Name>,
}

/// `take n [after $cursor]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Take {
    /// 1 to 1,000.
    pub count: u32,
    /// The cursor parameter.
    pub after: Option<Name>,
    /// The number, up to the cursor if there is one.
    pub span: Span,
}

/// A read document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    /// The `find` binding.
    pub find: Binding,
    /// `where` and `follow`, in the order written.
    pub clauses: Vec<Clause>,
    /// Whether `show` says `distinct`.
    pub distinct: bool,
    /// The columns.
    pub fields: Vec<Field>,
    /// The `take` line, if any.
    pub take: Option<Take>,
}

/// Whether a step is about a node or an edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementKind {
    /// A node.
    Node,
    /// An edge.
    Edge,
}

/// What a step of a write does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// `add x: T`
    Add(Binding),
    /// `node x: T by k = v` or `edge e: R by _id = v`
    Bind {
        /// `node` or `edge`.
        kind: ElementKind,
        /// The new alias and its type.
        binding: Binding,
        /// The property it is found by.
        property: Name,
        /// The value it must hold.
        value: ValueExpr,
    },
    /// `connect a through e: R to b`
    Connect {
        /// The source alias.
        from: Name,
        /// The new edge.
        edge: Binding,
        /// The destination alias.
        to: Name,
    },
    /// `set a.p = v, …`
    Set(Vec<(PropertyRef, ValueExpr)>),
    /// `clear a.p, …`
    Clear(Vec<PropertyRef>),
    /// `require …`
    Require(Predicate),
    /// `remove node x [with edges]`
    RemoveNode {
        /// The node.
        alias: Name,
        /// Whether its edges go too.
        with_edges: bool,
    },
    /// `remove edge e`
    RemoveEdge(Name),
}

/// One step, with the source it covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// What it does.
    pub kind: StepKind,
    /// The whole step.
    pub span: Span,
}

/// A write document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    /// The steps, in order.
    pub steps: Vec<Step>,
    /// The columns of its `show`, empty without one.
    pub show: Vec<Field>,
}

/// A request holds exactly one of these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Document {
    /// `find … show …`
    Read(Read),
    /// `write … end`
    Write(Write),
}
