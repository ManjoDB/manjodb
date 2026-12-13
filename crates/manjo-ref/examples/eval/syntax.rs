//! The two binding syntaxes of plan §8.15. The parser accepts `name: Type`; the
//! `Type as name` condition is converted to it before it runs.

/// How a document declares a binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    /// `name: Type`, the adopted form.
    Colon,
    /// `Type as name`, the form of revision 4.
    As,
}

impl Syntax {
    pub const ALL: [Self; 2] = [Self::Colon, Self::As];

    pub fn label(self) -> &'static str {
        match self {
            Self::Colon => "colon",
            Self::As => "as",
        }
    }
}

/// The words a binding can follow.
const BEFORE: [&str; 7] = ["find", "to", "from", "add", "node", "edge", "through"];

/// The words of a line that are outside strings, with where each starts.
fn words(line: &str) -> Vec<(usize, &str)> {
    let mut found = Vec::new();
    let (mut start, mut quoted, mut escaped) = (None, false, false);
    for (at, c) in line.char_indices().chain([(line.len(), ' ')]) {
        if quoted {
            quoted = escaped || c != '"';
            escaped = !escaped && c == '\\';
        } else if c.is_whitespace() || c == '"' {
            if let Some(start) = start.take() {
                found.push((start, &line[start..at]));
            }
            quoted = c == '"';
        } else if start.is_none() {
            start = Some(at);
        }
    }
    found
}

/// The first binding in the line written the other way, rewritten.
fn convert_one(line: &str, to: Syntax) -> Option<String> {
    let words = words(line);
    for (index, (_, keyword)) in words.iter().enumerate() {
        if !BEFORE.contains(keyword) {
            continue;
        }
        let word = |n: usize| words.get(index + n).copied();
        let Some((start, first)) = word(1) else {
            continue;
        };
        let (end, binding) = match to {
            Syntax::As => {
                // `alias: Type`, or `alias:Type`.
                let Some((alias, rest)) = first.split_once(':') else {
                    continue;
                };
                let (end, type_name) = if rest.is_empty() {
                    let Some((at, type_name)) = word(2) else {
                        continue;
                    };
                    (at + type_name.len(), type_name)
                } else {
                    (start + first.len(), rest)
                };
                (end, format!("{type_name} as {alias}"))
            }
            Syntax::Colon => match (word(2), word(3)) {
                (Some((_, "as")), Some((at, alias))) => {
                    (at + alias.len(), format!("{alias}: {first}"))
                }
                _ => continue,
            },
        };
        return Some(format!("{}{binding}{}", &line[..start], &line[end..]));
    }
    None
}

/// The document with every binding written the given way.
pub fn convert(source: &str, to: Syntax) -> String {
    let lines: Vec<String> = source
        .split('\n')
        .map(|line| {
            let mut line = line.to_owned();
            // A line holds at most a few bindings.
            for _ in 0..4 {
                match convert_one(&line, to) {
                    Some(next) => line = next,
                    None => break,
                }
            }
            line
        })
        .collect();
    lines.join("\n")
}
