//! What can go wrong, with the codes of `spec/errors.json`.

use std::fmt;

use manjo_core::{Catalog, CatalogCode, CatalogError, CatalogId, SchemaError};
use manjo_graph::{Element, store};
use manjo_mql::{Diagnostic, Span};

/// Which error. The code and the name are stable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    /// One that running MQL can report.
    Mql(manjo_mql::Code),
    /// One that changing the schema can report.
    Catalog(CatalogCode),
    /// `invalid_schema_document`
    InvalidSchemaDocument,
    /// `invalid_request`: a path request that makes no sense.
    InvalidRequest,
    /// `invalid_value`: a value in it that is none.
    InvalidValue,
    /// `cancelled`: the request was stopped.
    Cancelled,
    /// `writer_busy`
    WriterBusy,
    /// `storage_full`
    StorageFull,
    /// `storage_failed`
    StorageFailed,
    /// `corrupt`
    Corrupt,
    /// `overloaded`: others use what there is.
    Overloaded,
    /// `internal`
    Internal,
}

impl Code {
    /// The stable code, such as `T0004`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Mql(code) => code.code(),
            Self::Catalog(code) => code.code(),
            Self::InvalidSchemaDocument => SchemaError::CODE,
            Self::InvalidRequest => "P0001",
            Self::InvalidValue => "P0002",
            Self::WriterBusy => "T0004",
            Self::Cancelled => "T0005",
            Self::StorageFull => "T0006",
            Self::StorageFailed => "T0007",
            Self::Corrupt => "T0008",
            Self::Overloaded => "P0006",
            Self::Internal => "P0008",
        }
    }

    /// The stable name, such as `writer_busy`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Mql(code) => code.name(),
            Self::Catalog(code) => code.name(),
            Self::InvalidSchemaDocument => "invalid_schema_document",
            Self::InvalidRequest => "invalid_request",
            Self::InvalidValue => "invalid_value",
            Self::Cancelled => "cancelled",
            Self::WriterBusy => "writer_busy",
            Self::StorageFull => "storage_full",
            Self::StorageFailed => "storage_failed",
            Self::Corrupt => "corrupt",
            Self::Overloaded => "overloaded",
            Self::Internal => "internal",
        }
    }

    /// Whether the same request may succeed a little later, unchanged.
    pub fn is_worth_retrying(self) -> bool {
        matches!(self, Self::WriterBusy | Self::Overloaded)
    }

    /// What a write that ended like this has done (RFC-0005 §4).
    fn outcome(self) -> Outcome {
        match self {
            Self::StorageFailed | Self::Internal => Outcome::Unknown,
            Self::Mql(manjo_mql::Code::RequestExpired) => Outcome::Unknown,
            Self::Corrupt => Outcome::NotApplicable,
            _ => Outcome::NotCommitted,
        }
    }
}

/// Whether the attempt that failed has changed anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It has not.
    NotCommitted,
    /// Nobody knows. Look, before sending it again under another ID.
    Unknown,
    /// It was no write, or the question makes no sense.
    NotApplicable,
}

impl Outcome {
    /// The name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::NotCommitted => "not_committed",
            Self::Unknown => "unknown",
            Self::NotApplicable => "not_applicable",
        }
    }
}

/// Why something failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// Which error.
    pub code: Code,
    /// What is wrong, for people.
    pub message: String,
    /// Where in the MQL document.
    pub span: Option<Span>,
    /// The step of a migration, from 0.
    pub step: Option<usize>,
    /// How many objects are in the way of a migration.
    pub count: usize,
    /// Up to 10 of their IDs.
    pub ids: Vec<String>,
    /// Whether anything has changed.
    pub outcome: Outcome,
    /// Where a read can go on that reached a limit before it found a row (RFC-0011 §4).
    pub cursor: Option<Box<str>>,
}

/// The result of anything a database does.
pub type Result<T = (), E = Error> = std::result::Result<T, E>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "MANJO-{} {}: {}",
            self.code.code(),
            self.code.name(),
            self.message
        )
    }
}

impl std::error::Error for Error {}

impl Error {
    /// An error of a write.
    pub(crate) fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            span: None,
            step: None,
            count: 0,
            ids: Vec::new(),
            outcome: code.outcome(),
            cursor: None,
        }
    }

    pub(crate) fn mql(code: manjo_mql::Code, message: impl Into<String>) -> Self {
        Self::new(Code::Mql(code), message)
    }

    /// The same error of something that only reads.
    pub(crate) fn of_read(mut self) -> Self {
        self.outcome = Outcome::NotApplicable;
        self
    }

    /// Says things by name that the graph layer knows only by ID.
    pub(crate) fn of_graph(error: manjo_graph::Error, catalog: Option<&Catalog>) -> Self {
        use manjo_graph::Error as Graph;
        use manjo_mql::Code as Mql;
        let property = |id| property_name(catalog, id);
        let message = error.to_string();
        match error {
            Graph::Store(error) => error.into(),
            Graph::Schema(error) => (*error).into(),
            Graph::Corrupt(_) => Self::new(Code::Corrupt, message),
            // The caller did nothing wrong, and nothing was written.
            Graph::Format(_) => Self::new(Code::StorageFailed, message).of_read(),
            Graph::Exhausted => Self::new(Code::Internal, message),
            Graph::Conflict => Self::mql(
                Mql::IdempotencyConflict,
                "this request ID was used for another request",
            ),
            Graph::Fenced => Self::mql(Mql::IdempotencyConflict, message),
            Graph::Expired => Self::mql(Mql::RequestExpired, message),
            Graph::NotFound(_) => Self::mql(Mql::NotFound, message),
            Graph::NotAllowed => Self::mql(Mql::EndpointNotAllowed, message),
            Graph::HasEdges(_) => Self::mql(Mql::HasIncidentEdges, message),
            Graph::NotUnique { property: id, node } => {
                let message = format!("node {node} repeats a value of the unique {}", property(id));
                Self::mql(Mql::UniqueViolation, message)
            }
            Graph::Missing {
                property: id,
                element,
            } => {
                let message = format!("{element} lacks the required {}", property(id));
                Self::mql(Mql::RequiredMissing, message)
            }
            Graph::WrongKind { property: id } => {
                let message = format!("the value has another kind than {}", property(id));
                Self::mql(Mql::TypeMismatch, message)
            }
            Graph::TooLong => Self::mql(Mql::ValueTooLong, message),
            Graph::TooMany | Graph::TooMuch | Graph::TooManyObjects => {
                Self::mql(Mql::BudgetExceeded, message)
            }
        }
    }
}

/// `Type.property`, in quotes.
fn property_name(catalog: Option<&Catalog>, id: CatalogId) -> String {
    let found = catalog.and_then(|catalog| {
        let nodes = catalog.node_types().map(|(name, t)| (name, &t.properties));
        let edges = catalog.relationship_types();
        let edges = edges.map(|(name, t)| (name, &t.properties));
        nodes.chain(edges).find_map(|(owner, properties)| {
            let (name, _) = properties.iter().find(|(_, property)| property.id == id)?;
            Some(format!("`{owner}.{name}`"))
        })
    });
    found.unwrap_or_else(|| format!("property {}", id.get()))
}

impl From<manjo_graph::Error> for Error {
    fn from(error: manjo_graph::Error) -> Self {
        Self::of_graph(error, None)
    }
}

impl From<store::Error> for Error {
    fn from(error: store::Error) -> Self {
        use store::Error as Store;
        let code = match &error {
            Store::Full => Code::StorageFull,
            // Older snapshots are in the way, and will not be for ever.
            Store::Busy => Code::WriterBusy,
            Store::Io(_) | Store::Uncertain(_) | Store::Reopen => Code::StorageFailed,
            Store::Corrupt(_) => Code::Corrupt,
            // The graph layer keeps to the sizes that a store takes.
            Store::Size(_) => Code::Internal,
        };
        Self::new(code, error.to_string())
    }
}

impl From<CatalogError> for Error {
    fn from(error: CatalogError) -> Self {
        Self {
            step: error.step,
            count: error.count,
            ids: error.ids,
            ..Self::new(Code::Catalog(error.code), error.message)
        }
    }
}

impl From<SchemaError> for Error {
    fn from(error: SchemaError) -> Self {
        Self::new(Code::InvalidSchemaDocument, error.to_string())
    }
}

impl From<Diagnostic> for Error {
    fn from(diagnostic: Diagnostic) -> Self {
        Self {
            span: Some(diagnostic.span),
            ..Self::mql(diagnostic.code, diagnostic.message)
        }
    }
}

/// `Type name` for messages about an object that is not there.
pub(crate) fn not_found(element: Element) -> Error {
    Error::mql(manjo_mql::Code::NotFound, format!("there is no {element}"))
}

#[cfg(test)]
mod tests {
    use serde_json::Value as Json;

    use super::*;

    /// Every error a store can give, and what a client is told of it.
    #[test]
    fn every_storage_error_has_a_registered_code() {
        let what = String::new;
        let cases = [
            (store::Error::Full, "storage_full", Outcome::NotCommitted),
            (store::Error::Busy, "writer_busy", Outcome::NotCommitted),
            (store::Error::Io(what()), "storage_failed", Outcome::Unknown),
            (
                store::Error::Uncertain(what()),
                "storage_failed",
                Outcome::Unknown,
            ),
            (store::Error::Reopen, "storage_failed", Outcome::Unknown),
            (
                store::Error::Corrupt(what()),
                "corrupt",
                Outcome::NotApplicable,
            ),
            (store::Error::Size(what()), "internal", Outcome::Unknown),
        ];
        for (error, name, outcome) in cases {
            let found = Error::from(manjo_graph::Error::Store(error));
            assert_eq!((found.code.name(), found.outcome), (name, outcome));
        }
    }

    #[test]
    fn codes_agree_with_the_registry() {
        let registry: Json =
            serde_json::from_str(include_str!("../../../spec/errors.json")).unwrap();
        let mql = manjo_mql::Code::ALL.iter().map(|code| Code::Mql(*code));
        let catalog = CatalogCode::ALL.iter().map(|code| Code::Catalog(*code));
        let own = [
            Code::InvalidSchemaDocument,
            Code::InvalidRequest,
            Code::InvalidValue,
            Code::WriterBusy,
            Code::StorageFull,
            Code::StorageFailed,
            Code::Corrupt,
            Code::Internal,
        ];
        for code in mql.chain(catalog).chain(own) {
            let all = registry["errors"].as_array().unwrap();
            let found = all.iter().find(|entry| entry["code"] == code.code());
            let found = found.unwrap_or_else(|| panic!("{} is not registered", code.code()));
            assert_eq!(found["name"], code.name());
            assert_eq!(found["retryable"] != "no", code.is_worth_retrying());
        }
    }
}
