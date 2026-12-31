//! Makes a failing history smaller for as long as it fails in the same way.

use std::time::{Duration, Instant};

use serde_json::Value as Json;

use super::{Difference, replay};

/// Takes away what the failure does not need: steps, then lines of documents and
/// parts of migrations, then parts of the schema. Stops after `time` at the latest.
///
/// Returns the smaller history and how it fails, which is at the same kind of step.
/// `None` if the history does not fail when it is run again.
pub fn shrink(history: &Json, time: Duration) -> Option<(Json, Difference)> {
    let until = Instant::now() + time;
    let difference = replay(history).err()?;
    let mut best = Best {
        history: history.clone(),
        difference,
        until,
    };
    // Nothing after the failure matters.
    let keep = best.difference.step + 1;
    best.attempt(|history| steps(history).truncate(keep));
    loop {
        let before = size(&best.history);
        best.fewer(&|history| Some(steps(history)));
        for step in 0..steps(&mut best.history).len() {
            best.shorter(step);
            best.without_conditions(step);
            best.fewer(&|history| {
                steps(history)
                    .get_mut(step)?
                    .get_mut("steps")?
                    .as_array_mut()
            });
        }
        best.simpler_schema();
        if size(&best.history) == before || best.is_late() {
            return Some((best.history, best.difference));
        }
    }
}

fn size(history: &Json) -> usize {
    history.to_string().len()
}

fn steps(history: &mut Json) -> &mut Vec<Json> {
    history["steps"]
        .as_array_mut()
        .expect("a history has steps")
}

struct Best {
    history: Json,
    difference: Difference,
    until: Instant,
}

impl Best {
    fn is_late(&self) -> bool {
        Instant::now() >= self.until
    }

    /// Changes a copy, and takes it if it still fails in the same way.
    fn attempt(&mut self, change: impl FnOnce(&mut Json)) -> bool {
        if self.is_late() {
            return false;
        }
        let mut smaller = self.history.clone();
        change(&mut smaller);
        if smaller == self.history {
            return false;
        }
        match replay(&smaller) {
            Err(found) if found.what == self.difference.what => {
                self.history = smaller;
                self.difference = found;
                true
            }
            _ => false,
        }
    }

    /// Takes entries out of a list, first many at a time and then one by one.
    fn fewer(&mut self, list: &dyn Fn(&mut Json) -> Option<&mut Vec<Json>>) {
        let count = |best: &mut Self| list(&mut best.history).map_or(0, |list| list.len());
        let mut chunk = count(self).div_ceil(2);
        while chunk > 0 {
            // From the end, because later entries need earlier ones.
            let mut end = count(self);
            while end > 0 {
                let start = end.saturating_sub(chunk);
                self.attempt(|history| {
                    if let Some(list) = list(history).filter(|list| list.len() > 1) {
                        list.drain(start..end);
                    }
                });
                end = start.min(count(self));
            }
            chunk /= 2;
        }
    }

    /// Takes lines out of the document of a step, and the parameters they used.
    fn shorter(&mut self, step: usize) {
        let lines = |history: &mut Json| -> Vec<String> {
            let mql = steps(history)[step]["mql"].as_str().unwrap_or_default();
            mql.lines().map(str::to_owned).collect()
        };
        for line in (0..lines(&mut self.history).len()).rev() {
            self.attempt(|history| {
                let mut left = lines(history);
                if line < left.len() {
                    left.remove(line);
                }
                let mql = left.join("\n");
                let step = &mut steps(history)[step];
                if let Some(given) = step["params"].as_object_mut() {
                    given.retain(|name, _| uses(&mql, name));
                }
                step["mql"] = Json::from(mql);
            });
        }
    }

    /// Takes away the conditions of a path, and the parameters they used.
    fn without_conditions(&mut self, step: usize) {
        fn hops(request: &mut Json) -> Vec<&mut Json> {
            let Some(request) = request.as_object_mut() else {
                return Vec::new();
            };
            let of_kind = request
                .iter_mut()
                .filter(|(name, _)| ["steps", "finish"].contains(&name.as_str()));
            let hops = of_kind.flat_map(|(_, hops)| match hops {
                Json::Array(all) => all.iter_mut().collect(),
                one => vec![one],
            });
            hops.collect()
        }
        for hop in 0..hops(&mut steps(&mut self.history)[step]["request"]).len() {
            self.attempt(|history| {
                let request = &mut steps(history)[step]["request"];
                let mut texts = String::new();
                for (n, one) in hops(request).into_iter().enumerate() {
                    if n == hop {
                        one.as_object_mut().map(|one| one.remove("where"));
                    }
                    texts += one["where"].as_str().unwrap_or_default();
                }
                if let Some(given) = request["params"].as_object_mut() {
                    given.retain(|name, _| uses(&texts, name));
                }
            });
        }
    }

    fn simpler_schema(&mut self) {
        for kind in ["relationshipTypes", "nodeTypes"] {
            let names = |json: &Json| -> Vec<String> {
                json.as_object()
                    .into_iter()
                    .flat_map(|all| all.keys().cloned())
                    .collect()
            };
            for of in names(&self.history["schema"][kind]) {
                let gone = self.attempt(|history| {
                    let types = history["schema"][kind].as_object_mut();
                    types.map(|types| types.remove(&of));
                });
                if gone {
                    continue;
                }
                for name in names(&self.history["schema"][kind][&of]["properties"]) {
                    self.attempt(|history| {
                        let of = &mut history["schema"][kind][&of]["properties"];
                        of.as_object_mut().map(|all| all.remove(&name));
                    });
                }
            }
        }
    }
}

/// Whether a document has this parameter.
fn uses(mql: &str, name: &str) -> bool {
    mql.split('$').skip(1).any(|rest| {
        let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_');
        &rest[..end.unwrap_or(rest.len())] == name
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parameter_is_not_taken_for_a_longer_one() {
        assert!(uses("set a.b = $p1, a.c = $p", "p"));
        assert!(!uses("set a.b = $p1", "p"));
        assert!(uses("set a.b = $p1", "p1"));
    }
}
