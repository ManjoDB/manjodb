//! Tokens to the syntax tree, by recursive descent. Only predicates recurse, and
//! no deeper than the parenthesis limit.

use manjo_core::{Comparator, Value};

use crate::ast::{
    Binding, Clause, Direction, Document, ElementKind, Field, Follow, Name, Operand, Predicate,
    PropertyRef, Read, Step, StepKind, Take, ValueExpr, Write,
};
use crate::lexer::{Kind, Token, lex};
use crate::{Code, Diagnostic, Span};

const DOCUMENT_BYTES: usize = 64 * 1024;
const DEPTH: usize = 32;
const FOLLOWS: usize = 8;
const WHERES: usize = 32;
const FIELDS: usize = 64;
const STEPS: usize = 1000;
const TAKE: i64 = 1000;

/// The reserved words of plan §8.1.
const KEYWORDS: &[&str] = &[
    "find", "where", "follow", "through", "to", "from", "as", "show", "distinct", "take", "after",
    "write", "end", "add", "node", "edge", "by", "connect", "set", "clear", "require", "remove",
    "with", "edges", "and", "or", "not", "is", "missing", "present", "true", "false",
];

type Parsed<T> = Result<T, Diagnostic>;

/// Parses one document.
///
/// Names, types, and kinds are not checked here.
///
/// # Errors
///
/// The first lexical or syntax error, in source order.
pub fn parse(source: &str) -> Parsed<Document> {
    let mut parser = Parser::new(source)?;
    parser.skip_newline();
    let document = if parser.eat_word("write") {
        Document::Write(parser.write()?)
    } else if parser.eat_word("find") {
        Document::Read(parser.read()?)
    } else if parser.looks_like_cypher_start() {
        return Err(parser.cypher());
    } else {
        return Err(parser.unexpected("a document starts with `find` or `write`"));
    };
    parser.skip_newline();
    if !matches!(parser.peek().kind, Kind::End) {
        return Err(parser.stray("the document should end here"));
    }
    Ok(document)
}

/// Parses a condition that stands alone, without its `where`.
pub(crate) fn parse_condition(source: &str) -> Parsed<Predicate> {
    let mut parser = Parser::new(source)?;
    parser.skip_newline();
    let bare = match &parser.peek().kind {
        Kind::Word(name) if name != "e" => Some(name.clone()),
        _ => None,
    };
    // Where the `.` of a property should be.
    let second = parser.tokens.get(parser.at + 1).map(|token| token.span);
    let predicate = parser.predicate(0).map_err(|mut error| {
        let early = second.is_some_and(|second| error.span.start <= second.start);
        if let Some(name) = bare.filter(|_| early && error.code == Code::SyntaxError) {
            error.message = match KEYWORDS.contains(&name.as_str()) {
                true => "a condition starts with a property of the edge, such as `e._id`".into(),
                false => format!("a property of the edge is written `e.{name}`"),
            };
        }
        error
    })?;
    parser.skip_newline();
    if !matches!(parser.peek().kind, Kind::End) {
        return Err(parser.stray("the condition should end here"));
    }
    Ok(predicate)
}

fn diagnostic(code: Code, span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code,
        span,
        message: message.into(),
        related: Vec::new(),
    }
}

struct Parser<'a> {
    source: &'a str,
    /// Ends with `Kind::End`, which is never consumed.
    tokens: Vec<Token>,
    at: usize,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str) -> Parsed<Self> {
        if source.len() > DOCUMENT_BYTES {
            let message = "a document is at most 64 KiB";
            return Err(diagnostic(Code::LimitExceeded, Span::default(), message));
        }
        let tokens = lex(source);
        Ok(Self {
            source,
            tokens,
            at: 0,
        })
    }
}

impl Parser<'_> {
    fn peek(&self) -> &Token {
        &self.tokens[self.at]
    }

    fn peek_second(&self) -> &Kind {
        &self.tokens[(self.at + 1).min(self.tokens.len() - 1)].kind
    }

    fn advance(&mut self) -> Span {
        let span = self.peek().span;
        if !matches!(self.peek().kind, Kind::End) {
            self.at += 1;
        }
        span
    }

    /// From `start` to the end of the last token taken.
    fn since(&self, start: usize) -> Span {
        let end = self
            .at
            .checked_sub(1)
            .map_or(0, |last| self.tokens[last].span.end);
        Span {
            start,
            end: end.max(start),
        }
    }

    fn is_word(&self, word: &str) -> bool {
        matches!(&self.peek().kind, Kind::Word(w) if w == word)
    }

    fn is_mark(&self, mark: &str) -> bool {
        matches!(self.peek().kind, Kind::Mark(m) if m == mark)
    }

    fn eat_word(&mut self, word: &str) -> bool {
        let found = self.is_word(word);
        if found {
            self.advance();
        }
        found
    }

    fn eat_mark(&mut self, mark: &str) -> bool {
        let found = self.is_mark(mark);
        if found {
            self.advance();
        }
        found
    }

    fn skip_newline(&mut self) -> bool {
        let found = matches!(self.peek().kind, Kind::Newline);
        if found {
            self.advance();
        }
        found
    }

    /// The error for a token that does not fit. A bad token reports itself.
    fn unexpected(&self, expected: &str) -> Diagnostic {
        let token = self.peek();
        if let Kind::Bad(code, message) = &token.kind {
            return diagnostic(*code, token.span, message.clone());
        }
        diagnostic(Code::SyntaxError, token.span, expected)
    }

    /// The error for a token where a clause could start or the document end.
    fn stray(&self, expected: &str) -> Diagnostic {
        // `order by` and `when … if any`. Neither word is reserved.
        match ["order", "when"]
            .into_iter()
            .find(|word| self.is_word(word))
        {
            Some(word) => self.unsupported(self.peek().span, &format!("`{word}`")),
            None => self.unexpected(expected),
        }
    }

    fn unsupported(&self, span: Span, feature: &str) -> Diagnostic {
        diagnostic(
            Code::UnsupportedCapability,
            span,
            format!("{feature} needs a later profile (mql.v0_2); this is mql.v0_1"),
        )
    }

    fn cypher(&self) -> Diagnostic {
        diagnostic(
            Code::CypherSyntax,
            self.peek().span,
            "this is a Cypher pattern. In MQL write `find p: User`, then one line per edge, \
             such as `follow p through KNOWS to f: User` (`from` for the other direction)",
        )
    }

    fn looks_like_cypher_start(&self) -> bool {
        self.is_mark("(")
            || matches!(&self.peek().kind, Kind::Word(w) if w.eq_ignore_ascii_case("match"))
                && matches!(self.peek_second(), Kind::Mark("("))
    }

    fn word(&mut self, word: &str) -> Parsed<()> {
        if self.eat_word(word) {
            Ok(())
        } else {
            Err(self.unexpected(&format!("expected `{word}`")))
        }
    }

    fn mark(&mut self, mark: &str) -> Parsed<()> {
        if self.eat_mark(mark) {
            Ok(())
        } else {
            Err(self.unexpected(&format!("expected `{mark}`")))
        }
    }

    /// An alias or `as` name: an identifier that is free to use.
    fn alias(&mut self, what: &str) -> Parsed<Name> {
        if self.is_mark("(") {
            return Err(self.cypher());
        }
        let Kind::Word(text) = &self.peek().kind else {
            return Err(self.unexpected(&format!("expected {what}")));
        };
        if KEYWORDS.contains(&text.as_str()) {
            return Err(self.unexpected(&format!("expected {what}; `{text}` is a keyword")));
        }
        if text.starts_with('_') {
            return Err(self.unexpected("a name you choose cannot start with `_`"));
        }
        let text = text.clone();
        Ok(Name {
            text,
            span: self.advance(),
        })
    }

    /// A type or property name, which may be quoted.
    fn schema_name(&mut self, what: &str) -> Parsed<Name> {
        let text = match &self.peek().kind {
            Kind::Quoted(text) => text.clone(),
            Kind::Word(text) if !KEYWORDS.contains(&text.as_str()) => text.clone(),
            Kind::Word(text) => {
                let message =
                    format!("`{text}` is a keyword; to use it as a name, quote it: `{text}`");
                return Err(self.unexpected(&message));
            }
            _ => return Err(self.unexpected(&format!("expected {what}"))),
        };
        Ok(Name {
            text,
            span: self.advance(),
        })
    }

    /// Refuses `Type as name`, the order of an earlier design.
    fn check_type_first(&self) -> Parsed<()> {
        let (Kind::Word(first), Kind::Word(second)) = (&self.peek().kind, self.peek_second())
        else {
            return Ok(());
        };
        if second != "as" || KEYWORDS.contains(&first.as_str()) {
            return Ok(());
        }
        Err(diagnostic(
            Code::TypeFirstBinding,
            self.peek().span,
            format!("bindings are declared name first: `name: {first}`"),
        ))
    }

    fn binding(&mut self) -> Parsed<Binding> {
        self.check_type_first()?;
        let alias = self.alias("a name, as in `p: User`")?;
        self.mark(":")?;
        let type_name = self.schema_name("a type name")?;
        Ok(Binding { alias, type_name })
    }

    /// What follows the word `find`.
    fn read(&mut self) -> Parsed<Read> {
        let find = self.binding()?;
        let mut clauses = Vec::new();
        let (mut follows, mut wheres) = (0, 0);
        loop {
            if !self.skip_newline() {
                return Err(self.stray("expected a new line"));
            }
            let start = self.peek().span;
            if self.eat_word("where") {
                wheres += 1;
                if wheres > WHERES {
                    return Err(diagnostic(
                        Code::LimitExceeded,
                        start,
                        "at most 32 `where` clauses",
                    ));
                }
                clauses.push(Clause::Where(self.predicate(0)?));
            } else if self.eat_word("follow") {
                follows += 1;
                if follows > FOLLOWS {
                    return Err(diagnostic(
                        Code::LimitExceeded,
                        start,
                        "at most 8 `follow` clauses",
                    ));
                }
                clauses.push(Clause::Follow(self.follow()?));
            } else if self.eat_word("show") {
                break;
            } else {
                return Err(self.stray("expected `where`, `follow`, or `show`"));
            }
        }
        let distinct = self.eat_word("distinct");
        let fields = self.fields()?;
        let mut take = None;
        let take_next = matches!(self.peek().kind, Kind::Newline)
            && matches!(self.peek_second(), Kind::Word(w) if w == "take");
        if take_next {
            self.advance();
            self.advance();
            take = Some(self.take(distinct)?);
        }
        Ok(Read {
            find,
            clauses,
            distinct,
            fields,
            take,
        })
    }

    /// What follows the word `follow`.
    fn follow(&mut self) -> Parsed<Follow> {
        let source = self.alias("the binding to follow from")?;
        // `p-[…]->` and `p<-[…]-`.
        if self.is_mark("-") || self.is_mark("<") {
            return Err(self.cypher());
        }
        self.word("through")?;
        if self.is_mark("[") {
            return Err(self.cypher());
        }
        let mut edge_alias = None;
        if matches!(self.peek_second(), Kind::Mark(":")) {
            edge_alias = Some(self.alias("an edge name")?);
            self.advance();
        }
        let edge_type = self.schema_name("a relationship type")?;
        let direction = if self.eat_word("to") {
            Direction::To
        } else if self.eat_word("from") {
            Direction::From
        } else {
            return Err(self.unexpected("expected `to` or `from`"));
        };
        self.check_type_first()?;
        if let Kind::Word(word) = &self.peek().kind
            && !KEYWORDS.contains(&word.as_str())
            && !matches!(self.peek_second(), Kind::Mark(":"))
        {
            return Err(diagnostic(
                Code::AnonymousEndpoint,
                self.peek().span,
                format!("a destination needs a name of its own, as in `from owner: {word}`"),
            ));
        }
        let target = self.binding()?;
        Ok(Follow {
            source,
            edge_alias,
            edge_type,
            direction,
            target,
        })
    }

    fn property(&mut self) -> Parsed<PropertyRef> {
        let alias = self.alias("a property, as in `p.name`")?;
        self.mark(".")?;
        let property = self.schema_name("a property name")?;
        Ok(PropertyRef { alias, property })
    }

    /// The fields of `show`.
    fn fields(&mut self) -> Parsed<Vec<Field>> {
        let mut fields = Vec::new();
        loop {
            if fields.len() == FIELDS {
                return Err(diagnostic(
                    Code::LimitExceeded,
                    self.peek().span,
                    "at most 64 fields in `show`",
                ));
            }
            if self.is_word("count") && matches!(self.peek_second(), Kind::Mark("(")) {
                return Err(self.unsupported(self.peek().span, "`count`"));
            }
            let property = self.property()?;
            let rename = if self.eat_word("as") {
                Some(self.alias("a column name")?)
            } else {
                None
            };
            fields.push(Field { property, rename });
            if !self.eat_mark(",") {
                return Ok(fields);
            }
        }
    }

    /// What follows the word `take`.
    fn take(&mut self, distinct: bool) -> Parsed<Take> {
        let written = self.peek().span.start;
        let count = match self.peek().kind {
            Kind::Int(count) if count > TAKE => {
                return Err(diagnostic(
                    Code::LimitExceeded,
                    self.peek().span,
                    "`take` is at most 1,000",
                ));
            }
            Kind::Int(count) => u32::try_from(count).ok().filter(|count| *count > 0),
            _ => None,
        };
        let Some(count) = count else {
            return Err(self.unexpected("expected a count from 1 to 1,000"));
        };
        self.advance();
        let start = self.peek().span.start;
        let mut after = None;
        if self.eat_word("after") {
            let Kind::Parameter(text) = &self.peek().kind else {
                return Err(self.unexpected("`after` takes a cursor parameter, such as `$cursor`"));
            };
            let text = text.clone();
            after = Some(Name {
                text,
                span: self.advance(),
            });
            if distinct {
                return Err(self.unsupported(self.since(start), "`after` with `distinct`"));
            }
        }
        let span = self.since(written);
        Ok(Take { count, after, span })
    }

    fn value(&mut self) -> Parsed<ValueExpr> {
        let value = match &self.peek().kind {
            Kind::Parameter(text) => {
                let text = text.clone();
                return Ok(ValueExpr::Parameter(Name {
                    text,
                    span: self.advance(),
                }));
            }
            Kind::String(text) => Value::String(text.clone()),
            Kind::Int(int) => Value::Int(*int),
            Kind::Float(float) => Value::Float(*float),
            Kind::Word(word) if word == "true" => Value::Bool(true),
            Kind::Word(word) if word == "false" => Value::Bool(false),
            _ => return Err(self.unexpected("expected a value or a parameter")),
        };
        Ok(ValueExpr::Literal(value, self.advance()))
    }

    /// `depth` counts the open parentheses around this predicate.
    fn predicate(&mut self, depth: usize) -> Parsed<Predicate> {
        let mut parts = Vec::new();
        let mut spans = Vec::new();
        let mut joins: Vec<&str> = Vec::new();
        loop {
            let start = self.peek().span.start;
            parts.push(self.negated(depth)?);
            spans.push(self.since(start));
            let Some(join) = ["and", "or"].into_iter().find(|word| self.is_word(word)) else {
                break;
            };
            self.advance();
            joins.push(join);
        }
        let Some(&first) = joins.first() else {
            return Ok(parts.remove(0));
        };
        if let Some(switch) = joins.iter().position(|join| *join != first) {
            return Err(self.mixed(&spans, first, joins[switch], switch));
        }
        Ok(if first == "and" {
            Predicate::All(parts)
        } else {
            Predicate::Any(parts)
        })
    }

    /// The error for `a and b or c`, showing both ways to parenthesize it.
    /// `switch` is the index of the first join that differs from the first.
    fn mixed(&self, spans: &[Span], first: &str, other: &str, switch: usize) -> Diagnostic {
        let text = |from: usize, to: usize| &self.source[spans[from].start..spans[to].end];
        let last = spans.len() - 1;
        let message = format!(
            "`and` and `or` need parentheses. Write `({}) {other} {}` or `{} {first} ({})`",
            text(0, switch),
            text(switch + 1, last),
            text(0, switch - 1),
            text(switch, last),
        );
        let span = Span {
            start: spans[0].start,
            end: spans[last].end,
        };
        diagnostic(Code::MixedAndOr, span, message)
    }

    fn negated(&mut self, depth: usize) -> Parsed<Predicate> {
        if self.eat_word("not") {
            return Ok(Predicate::Not(Box::new(self.atom(depth)?)));
        }
        self.atom(depth)
    }

    fn atom(&mut self, depth: usize) -> Parsed<Predicate> {
        if self.is_mark("(") {
            if depth == DEPTH {
                let message = "at most 32 nested parentheses";
                return Err(diagnostic(Code::LimitExceeded, self.peek().span, message));
            }
            self.advance();
            let inner = self.predicate(depth + 1)?;
            self.mark(")")?;
            return Ok(inner);
        }
        let start = self.peek().span.start;
        let left = self.property()?;
        if self.eat_word("is") {
            let present = if self.eat_word("present") {
                true
            } else if self.eat_word("missing") {
                false
            } else {
                return Err(self.unexpected("expected `missing` or `present`"));
            };
            return Ok(Predicate::Presence {
                property: left,
                present,
                span: self.since(start),
            });
        }
        if self.is_word("in") {
            return Err(self.unsupported(self.peek().span, "`in`"));
        }
        let comparator = match self.peek().kind {
            Kind::Mark("=") => Comparator::Equal,
            Kind::Mark("!=") => Comparator::NotEqual,
            Kind::Mark("<") => Comparator::Less,
            Kind::Mark("<=") => Comparator::LessOrEqual,
            Kind::Mark(">") => Comparator::Greater,
            Kind::Mark(">=") => Comparator::GreaterOrEqual,
            _ => return Err(self.unexpected("expected a comparison or `is`")),
        };
        self.advance();
        let property_next = match &self.peek().kind {
            Kind::Quoted(_) => true,
            Kind::Word(word) => word != "true" && word != "false",
            _ => false,
        };
        let right = if property_next {
            Operand::Property(self.property()?)
        } else {
            Operand::Value(self.value()?)
        };
        Ok(Predicate::Compare {
            left,
            comparator,
            right,
            span: self.since(start),
        })
    }

    /// What follows the word `write`.
    fn write(&mut self) -> Parsed<Write> {
        let opening = self.tokens[self.at - 1].span;
        let missing_end = || diagnostic(Code::MissingEnd, opening, "this `write` has no `end`");
        let mut steps = Vec::new();
        let mut show = Vec::new();
        loop {
            if !self.skip_newline() {
                return Err(match self.peek().kind {
                    Kind::End => missing_end(),
                    _ => self.unexpected("expected a new line"),
                });
            }
            if matches!(self.peek().kind, Kind::End) {
                return Err(missing_end());
            }
            if steps.is_empty() && (self.is_word("end") || self.is_word("show")) {
                return Err(self.unexpected("a write needs at least one step"));
            }
            if self.eat_word("end") {
                return Ok(Write { steps, show });
            }
            if !show.is_empty() {
                return Err(self.unexpected("`show` is the last line before `end`"));
            }
            if self.eat_word("show") {
                show = self.fields()?;
                continue;
            }
            if steps.len() == STEPS {
                return Err(diagnostic(
                    Code::LimitExceeded,
                    self.peek().span,
                    "at most 1,000 steps",
                ));
            }
            steps.push(self.step()?);
        }
    }

    fn step(&mut self) -> Parsed<Step> {
        let start = self.peek().span.start;
        let kind = if self.eat_word("add") {
            StepKind::Add(self.binding()?)
        } else if self.eat_word("node") {
            self.bind(ElementKind::Node)?
        } else if self.eat_word("edge") {
            self.bind(ElementKind::Edge)?
        } else if self.eat_word("connect") {
            let from = self.alias("the source binding")?;
            self.word("through")?;
            let edge = self.binding()?;
            self.word("to")?;
            let to = self.alias("the destination binding")?;
            StepKind::Connect { from, edge, to }
        } else if self.eat_word("set") {
            let mut assignments = Vec::new();
            loop {
                let property = self.property()?;
                self.mark("=")?;
                assignments.push((property, self.value()?));
                if !self.eat_mark(",") {
                    break;
                }
            }
            StepKind::Set(assignments)
        } else if self.eat_word("clear") {
            let mut properties = vec![self.property()?];
            while self.eat_mark(",") {
                properties.push(self.property()?);
            }
            StepKind::Clear(properties)
        } else if self.eat_word("require") {
            StepKind::Require(self.predicate(0)?)
        } else if self.eat_word("remove") {
            self.remove()?
        } else {
            return Err(self.unexpected("expected a step or `end`"));
        };
        Ok(Step {
            kind,
            span: self.since(start),
        })
    }

    /// What follows `node` or `edge`.
    fn bind(&mut self, kind: ElementKind) -> Parsed<StepKind> {
        let binding = self.binding()?;
        self.word("by")?;
        let property = self.schema_name("a property name")?;
        self.mark("=")?;
        let value = self.value()?;
        Ok(StepKind::Bind {
            kind,
            binding,
            property,
            value,
        })
    }

    /// What follows `remove`.
    fn remove(&mut self) -> Parsed<StepKind> {
        if self.eat_word("edge") {
            return Ok(StepKind::RemoveEdge(self.alias("the edge binding")?));
        }
        if !self.eat_word("node") {
            return Err(self.unexpected("expected `node` or `edge`"));
        }
        let alias = self.alias("the node binding")?;
        let with_edges = self.eat_word("with");
        if with_edges {
            self.word("edges")?;
        }
        Ok(StepKind::RemoveNode { alias, with_edges })
    }
}
