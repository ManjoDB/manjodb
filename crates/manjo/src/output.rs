//! What people read: tables, and what a write did.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use manjo_core::Value;
use manjo_mql::ir::Constant;
use manjo_ref::{Column, Page};
use serde_json::Value as Json;

/// A value on one line, with nothing a terminal would act on.
fn cell(value: &Option<Constant>) -> String {
    match value {
        None => value_cell(None),
        Some(Constant::Value(value)) => value_cell(Some(value)),
        Some(Constant::Node(id)) => id.to_string(),
        Some(Constant::Edge(id)) => id.to_string(),
    }
}

pub(crate) fn value_cell(value: Option<&Value>) -> String {
    match value {
        None => "(missing)".to_owned(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Int(i)) => i.to_string(),
        Some(Value::Float(f)) => format!("{:?}", f.get()),
        Some(Value::String(text)) => printable(text),
    }
}

pub(crate) fn printable(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            let escaped = c.is_control().then(|| c.escape_default());
            let plain = (!c.is_control()).then_some(c);
            escaped.into_iter().flatten().chain(plain)
        })
        .collect()
}

pub(crate) fn records(columns: &[Column], rows: &[Vec<Option<Constant>>]) -> String {
    let header: Vec<String> = columns.iter().map(|c| printable(&c.name)).collect();
    let header: Vec<&str> = header.iter().map(String::as_str).collect();
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| row.iter().map(cell).collect())
        .collect();
    table(&header, &rows)
}

/// Cells in columns as wide as they need.
pub(crate) fn table(header: &[&str], rows: &[Vec<String>]) -> String {
    let header: Vec<String> = header.iter().map(|&name| name.to_owned()).collect();
    let widths: Vec<usize> = header
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let cells = rows.iter().map(|row| row[i].chars().count());
            cells.chain([name.chars().count()]).max().unwrap_or(0)
        })
        .collect();
    let line = |cells: &[String]| {
        let padded: Vec<String> = cells
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        format!("{}\n", padded.join("  ").trim_end())
    };
    let rule: Vec<String> = widths.iter().map(|width| "-".repeat(*width)).collect();
    let mut out = line(&header) + &line(&rule);
    for row in rows {
        out += &line(row);
    }
    out
}

pub(crate) fn fixture_page(page: &Page) -> String {
    let more = more(
        page.rows.len(),
        page.has_more,
        page.cursor.as_deref(),
        page.limit,
        None,
    );
    records(&page.columns, &page.rows) + &more
}

/// What stands below the rows: their number, and how to get the next ones.
/// `early` says what ended the page before it was full.
pub(crate) fn more(
    count: usize,
    has_more: bool,
    cursor: Option<&str>,
    limit: u32,
    early: Option<&str>,
) -> String {
    let plural = if count == 1 { "" } else { "s" };
    let mut out = format!("\n{count} row{plural}\n");
    if let Some(early) = early {
        let _ = writeln!(out, "These are not all: the page ended early, {early}.");
    }
    match cursor {
        Some(cursor) => {
            let _ = writeln!(
                out,
                "{}: end the query with `take {limit} after $cursor`, and add --param cursor={cursor}",
                if early.is_some() {
                    "To go on"
                } else {
                    "More rows"
                }
            );
        }
        None if has_more => out += "More rows exist, and `distinct` has no cursor yet.\n",
        None => {}
    }
    out
}

/// What a receipt says, with the row of `show` as a table.
pub(crate) fn receipt(row: Option<String>, body: &Json) -> String {
    let mut out = row.map_or(String::new(), |row| row + "\n");
    let mut changed = false;
    for of in ["nodes", "edges"] {
        for (name, counts) in body["counts"][of].as_object().into_iter().flatten() {
            let counts = ["created", "updated", "removed"].map(|what| (what, &counts[what]));
            let parts = counts.iter().filter(|(_, count)| count.as_u64() > Some(0));
            let parts: Vec<String> = parts
                .map(|(what, count)| format!("{count} {what}"))
                .collect();
            let _ = writeln!(out, "{}: {}", printable(name), parts.join(", "));
            changed = true;
        }
    }
    if !changed {
        out += "Nothing changes.\n";
    }
    out
}

/// Counts by type, on one line.
pub(crate) fn counts(all: &BTreeMap<String, u64>, one: &str) -> String {
    let count: u64 = all.values().sum();
    format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}
