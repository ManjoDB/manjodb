//! Errors the front end reports, with their place in the source (RFC-0002 §8).

/// A range of the source, in bytes. The end is exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    /// The first byte.
    pub start: usize,
    /// One past the last byte.
    pub end: usize,
}

/// The line and column of a byte offset, both from 1. Columns count Unicode
/// scalar values, and a leading byte-order mark does not count.
pub fn position(source: &str, offset: usize) -> (usize, usize) {
    let before = source.get(..offset).unwrap_or(source);
    let before = before.strip_prefix('\u{feff}').unwrap_or(before);
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    let line = 1 + before.matches('\n').count();
    (line, 1 + before[line_start..].chars().count())
}

macro_rules! codes {
    ($($variant:ident = $code:literal $name:literal,)*) => {
        /// The errors of `spec/errors.json` that running MQL can report.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Code {
            $(#[doc = $name] $variant,)*
        }

        impl Code {
            /// Whether the front end can report it, without running the document.
            pub fn is_static(self) -> bool {
                self.code() < "Q4"
            }

            /// Every code, in numeric order.
            pub const ALL: &[Self] = &[$(Self::$variant,)*];

            /// The stable code, such as `Q0001`.
            pub fn code(self) -> &'static str {
                match self {
                    $(Self::$variant => $code,)*
                }
            }

            /// The stable name, such as `syntax_error`.
            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }
        }
    };
}

codes! {
    SyntaxError = "Q0001" "syntax_error",
    BadToken = "Q0002" "bad_token",
    LimitExceeded = "Q0003" "limit_exceeded",
    MixedAndOr = "Q0007" "mixed_and_or",
    MissingEnd = "Q0008" "missing_end",
    UnsupportedCapability = "Q0009" "unsupported_capability",
    AnonymousEndpoint = "Q0010" "anonymous_endpoint",
    TypeFirstBinding = "Q0011" "type_first_binding",
    CypherSyntax = "Q0012" "cypher_syntax",
    DuplicateBinding = "Q1002" "duplicate_binding",
    UnboundName = "Q1004" "unbound_name",
    WrongBindingKind = "Q1006" "wrong_binding_kind",
    DuplicateOutputKey = "Q1010" "duplicate_output_key",
    DuplicateAssignment = "Q1011" "duplicate_assignment",
    RemovedAlias = "Q1012" "removed_alias",
    KeyNeedsName = "Q1013" "key_needs_name",
    UnknownType = "Q2001" "unknown_type",
    UnknownProperty = "Q2002" "unknown_property",
    TypeMismatch = "Q2003" "type_mismatch",
    EndpointNotAllowed = "Q2011" "endpoint_not_allowed",
    MetadataReadOnly = "Q2012" "metadata_read_only",
    PropertyNotUnique = "Q2015" "property_not_unique",
    MissingParameter = "Q3001" "missing_parameter",
    UnusedParameter = "Q3002" "unused_parameter",
    NullParameter = "Q3003" "null_parameter",
    ParameterKind = "Q3004" "parameter_kind",
    InvalidId = "Q3005" "invalid_id",
    BudgetExceeded = "Q4001" "budget_exceeded",
    InvalidCursor = "Q4002" "invalid_cursor",
    DeadlineExceeded = "Q4003" "deadline_exceeded",
    NotFound = "Q5001" "not_found",
    WrongType = "Q5002" "wrong_type",
    AmbiguousMatch = "Q5003" "ambiguous_match",
    RequirementFailed = "Q5004" "requirement_failed",
    HasIncidentEdges = "Q5005" "has_incident_edges",
    RemovedObject = "Q5006" "removed_object",
    RequiredMissing = "Q5007" "required_missing",
    UniqueViolation = "Q5008" "unique_violation",
    ValueTooLong = "Q5009" "value_too_long",
    InvalidRequestId = "T0001" "invalid_request_id",
    RequestExpired = "T0002" "request_expired",
    IdempotencyConflict = "T0003" "idempotency_conflict",
}

/// One error in a document. The document is never corrected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Which error.
    pub code: Code,
    /// Where it is.
    pub span: Span,
    /// What is wrong, and how to fix it.
    pub message: String,
    /// Other places that explain it, such as where a name was first bound.
    pub related: Vec<Span>,
}

impl Diagnostic {
    /// The form people read, such as `MANJO-Q0001 line 2, col 7: …`.
    pub fn render(&self, source: &str) -> String {
        let (line, column) = position(source, self.span.start);
        format!(
            "MANJO-{} line {line}, col {column}: {}",
            self.code.code(),
            self.message
        )
    }
}
