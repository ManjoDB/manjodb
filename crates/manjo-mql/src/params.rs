//! Arguments for a bound document, and its signature (RFC-0002 §4).

use std::collections::BTreeMap;

use manjo_core::{Float, Value};
use serde_json::{Value as Json, json};

use crate::ir::{Bound, Column, Constant, Parameter, Statement, Ty};
use crate::{Code, Diagnostic, Span};

/// The most bytes of names and values one request may send.
const ARGUMENT_BYTES: usize = 1 << 20;

impl Bound {
    /// Checks the values sent with the request, and returns them in the order of
    /// [`Bound::parameters`]. `None` is a `null`.
    ///
    /// # Errors
    ///
    /// The first parameter that is missing, null, or of the wrong kind, then any
    /// value no parameter uses.
    pub fn arguments(
        &self,
        given: &BTreeMap<String, Option<Value>>,
    ) -> Result<Vec<Constant>, Diagnostic> {
        let bytes: usize = given
            .iter()
            .map(|(name, value)| {
                name.len()
                    + match value {
                        Some(Value::String(text)) => text.len(),
                        _ => 8,
                    }
            })
            .sum();
        if bytes > ARGUMENT_BYTES {
            let message = "parameters are at most 1 MiB in all";
            return Err(error(Code::LimitExceeded, Span::default(), message));
        }

        let mut arguments = Vec::with_capacity(self.parameters.len());
        for parameter in &self.parameters {
            let name = &parameter.name;
            let value = match given.get(name) {
                Some(Some(value)) => value,
                Some(None) => {
                    let message = format!(
                        "`${name}` is null, and parameters cannot be; use `clear` or `is missing`"
                    );
                    return Err(error(Code::NullParameter, parameter.span, message));
                }
                None => {
                    let message = format!("`${name}` was not sent");
                    return Err(error(Code::MissingParameter, parameter.span, message));
                }
            };
            arguments.push(convert(parameter, value)?);
        }

        let unused = given
            .keys()
            .find(|name| !self.parameters.iter().any(|p| p.name == **name));
        match unused {
            Some(name) => {
                let message = format!("the document has no parameter `${name}`");
                Err(error(Code::UnusedParameter, Span::default(), message))
            }
            None => Ok(arguments),
        }
    }

    /// The query signature (plan §14.5): the kinds of parameters and columns.
    pub fn signature(&self) -> Json {
        let (statement, columns): (_, &[Column]) = match &self.statement {
            Statement::Read(read) => ("read", &read.columns),
            Statement::Write(write) => ("write", &write.columns),
        };
        let parameters: Vec<Json> = self
            .parameters
            .iter()
            .map(|p| json!({"name": p.name, "kind": p.ty.name()}))
            .collect();
        let columns: Vec<Json> = columns
            .iter()
            .map(|column| {
                json!({
                    "name": column.key,
                    "kind": column.property.ty.name(),
                    "may_be_missing": column.property.nullable,
                })
            })
            .collect();
        json!({
            "profile": "mql.v0_1",
            "statement": statement,
            "parameters": parameters,
            "columns": columns,
        })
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

/// The float equal to an integer, if there is one.
pub(crate) fn exact_float(int: i64) -> Option<Float> {
    let float = int as f64;
    // `i128` holds 2^63, which `i64::MAX` rounds up to.
    Float::new(float).filter(|_| float as i128 == i128::from(int))
}

fn convert(parameter: &Parameter, value: &Value) -> Result<Constant, Diagnostic> {
    let wrong = || {
        let message = format!(
            "`${}` needs a value of kind {}",
            parameter.name,
            parameter.ty.name()
        );
        error(Code::ParameterKind, parameter.span, message)
    };
    let invalid = || {
        let message = format!("`${}` is not a valid ID", parameter.name);
        error(Code::InvalidId, parameter.span, message)
    };
    Ok(match (parameter.ty, value) {
        (Ty::Unknown, _)
        | (Ty::Boolean, Value::Bool(_))
        | (Ty::Int, Value::Int(_))
        | (Ty::Float, Value::Float(_))
        | (Ty::String, Value::String(_)) => Constant::Value(value.clone()),
        (Ty::Float, Value::Int(int)) => {
            Constant::Value(Value::Float(exact_float(*int).ok_or_else(wrong)?))
        }
        (Ty::NodeId, Value::String(text)) => Constant::Node(text.parse().map_err(|_| invalid())?),
        (Ty::EdgeId, Value::String(text)) => Constant::Edge(text.parse().map_err(|_| invalid())?),
        _ => return Err(wrong()),
    })
}
