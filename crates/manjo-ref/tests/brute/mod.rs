//! Paths by listing every walk (RFC-0007 §10). It shares nothing with either
//! implementation, and both are tested against it.

use std::collections::BTreeMap;

use serde_json::{Value as Json, json};

/// A small generator, so that a failure can be repeated.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }
}

/// An edge: its type, source, destination, and value, where 0 stands for none. Its ID
/// is its place, from 1.
type Edge = (&'static str, u64, u64, u64);

/// Conditions of RFC-0010, and whether each is true of a value.
type Condition = (&'static str, fn(u64) -> bool);
const CONDITIONS: [Condition; 5] = [
    ("e.v = 1", |v| v == 1),
    ("e.v != 1", |v| v != 0 && v != 1),
    ("not (e.v >= $two)", |v| v == 1),
    ("e.v is missing or e.v = $two", |v| v == 0 || v == 2),
    ("e.v is present", |v| v != 0),
];

fn step(dice: &mut Dice) -> Json {
    let direction = ["in", "out"][dice.roll(2) as usize];
    let types = [json!(["A"]), json!(["B"]), json!(["B", "A"])][dice.roll(3) as usize].clone();
    let mut step = json!({"direction": direction, "types": types});
    if dice.roll(2) == 0 {
        step["where"] = json!(CONDITIONS[dice.roll(5) as usize].0);
    }
    step
}

/// Whether a step takes an edge with this value.
fn passes(step: &Json, value: u64) -> bool {
    let mut all = CONDITIONS.iter();
    all.find(|(text, _)| step["where"] == *text)
        .is_none_or(|(_, holds)| holds(value))
}

/// Every hop from a node by a step, as (edge, node).
fn hops(edges: &[Edge], node: u64, step: &Json) -> Vec<(u64, u64)> {
    let types = step["types"].as_array().unwrap();
    let numbered = edges.iter().zip(1..);
    let found = numbered
        .filter(|((name, _, _, value), _)| types.iter().any(|t| t == name) && passes(step, *value));
    let ends = found.map(|(&(_, from, to, _), id)| match step["direction"] == "in" {
        true => (id, to, from),
        false => (id, from, to),
    });
    let mine = ends.filter(|(_, near, _)| *near == node);
    mine.map(|(id, _, far)| (id, far)).collect()
}

/// Lists every walk, and keeps the shortest and then first to each node at each
/// position. Position 99 is `finish`.
fn brute(edges: &[Edge], request: &Json, depth: usize) -> BTreeMap<(usize, u64, usize), Vec<u64>> {
    let steps = request["steps"].as_array().unwrap();
    let mut best: BTreeMap<(u64, usize), Vec<u64>> = BTreeMap::new();
    let mut walks = vec![(1, Vec::new())];
    for taken in 0..depth {
        let mut longer = Vec::new();
        for (node, walk) in &walks {
            let mut go = |step: &Json, position| {
                for (edge, far) in hops(edges, *node, step) {
                    let mut path = walk.clone();
                    path.push(edge);
                    let kept = best.entry((far, position)).or_insert_with(|| path.clone());
                    if (path.len(), &path) < (kept.len(), kept) {
                        kept.clone_from(&path);
                    }
                    if position != 99 {
                        longer.push((far, path));
                    }
                }
            };
            go(&steps[taken % steps.len()], taken % steps.len() + 1);
            if taken % steps.len() == 0 && !request["finish"].is_null() {
                go(&request["finish"], 99);
            }
        }
        walks = longer;
    }
    let keyed = best.into_iter();
    keyed
        .map(|((n, p), path)| ((path.len(), n, p), path))
        .collect()
}

fn ids(json: &Json) -> Vec<u64> {
    let ids = json.as_array().unwrap().iter();
    ids.map(|id| id.as_str().unwrap().parse().unwrap())
        .collect()
}

/// Compares an implementation with brute force on small random graphs: `open` makes a
/// database of a schema and data, and `call` runs `reach` or `shortest_path`.
pub fn agree<D>(
    rounds: usize,
    open: impl Fn(&str, &str) -> D,
    call: impl Fn(&D, &str, &Json) -> Json,
) {
    let schema = json!({"format": 1, "nodeTypes": {"N": {}}, "relationshipTypes": {
        "A": {"endpoints": [{"from": "N", "to": "N"}],
              "properties": {"v": {"kind": "int", "optional": true}}},
        "B": {"endpoints": [{"from": "N", "to": "N"}], "undeclared": "allow"}}})
    .to_string();
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let position = |p: &Json| p.as_u64().map_or(99, |p| p as usize);
    for round in 0..rounds {
        let nodes = 2 + dice.roll(4);
        let count = 1 + dice.roll(7);
        let edges: Vec<Edge> = (0..count)
            .map(|_| {
                let name = ["A", "B"][dice.roll(2) as usize];
                let (from, to) = (1 + dice.roll(nodes), 1 + dice.roll(nodes));
                (name, from, to, dice.roll(3))
            })
            .collect();
        let mut lines = vec![json!({"next_node_id": nodes + 1, "next_edge_id": count + 1})];
        lines.extend((1..=nodes).map(|n| json!({"node": n.to_string(), "type": "N"})));
        lines.extend(edges.iter().zip(1..).map(|((name, from, to, value), id)| {
            let id: u64 = id;
            let mut edge = json!({"edge": id.to_string(), "type": name,
                                  "from": from.to_string(), "to": to.to_string()});
            if *value != 0 {
                edge["properties"] = json!({"v": value});
            }
            edge
        }));
        let lines: Vec<String> = lines.iter().map(Json::to_string).collect();
        let db = open(&schema, &lines.join("\n"));

        let depth = 1 + dice.roll(5) as usize;
        let steps: Vec<Json> = (0..=dice.roll(3)).map(|_| step(&mut dice)).collect();
        let mut request = json!({"start": {"id": "1"}, "steps": steps, "max_depth": depth});
        if dice.roll(2) == 0 {
            request["finish"] = step(&mut dice);
        }
        if request.to_string().contains("$two") {
            request["params"] = json!({"two": 2});
        }
        let expected = brute(&edges, &request, depth);
        let why = format!("round {round}: {edges:?} {request}");

        let body = call(&db, "reach", &request);
        let rows = body["results"].as_array().unwrap().iter();
        let found: Vec<_> = rows
            .map(|r| {
                let node: u64 = r["node"].as_str().unwrap().parse().unwrap();
                let key = (
                    r["depth"].as_u64().unwrap() as usize,
                    node,
                    position(&r["position"]),
                );
                (key, ids(&r["path"]["edges"]))
            })
            .collect();
        // The start is searched through, and never a result.
        let others = expected
            .clone()
            .into_iter()
            .filter(|((_, n, _), _)| *n != 1);
        assert_eq!(found, others.collect::<Vec<_>>(), "{why}");

        // The nearest are the first of all, and the numbers are those of all.
        let nearest = dice.roll(6) as usize;
        let mut some = request.clone();
        some["nearest"] = json!(nearest);
        let some = call(&db, "reach", &some);
        let all = body["results"].as_array().unwrap();
        let shown = &all[..nearest.min(all.len())];
        assert_eq!(
            some["results"],
            json!(shown),
            "{why}, the nearest {nearest}"
        );
        assert_eq!(some["total"], all.len(), "{why}");
        let deepest = all
            .last()
            .map_or(0, |last| last["depth"].as_u64().unwrap() + 1);
        let at = |depth| all.iter().filter(|r| r["depth"] == depth).count();
        let by_depth: Vec<usize> = (0..deepest).map(at).collect();
        assert_eq!(some["total_by_depth"], json!(by_depth), "{why}");

        for target in 1..=nodes {
            request["target"] = json!({"id": target.to_string()});
            request["min_depth"] = json!(1);
            let body = call(&db, "shortest_path", &request);
            // The keys order by depth, then position for one node.
            let nearest = expected.iter().find(|((_, n, _), _)| *n == target);
            match nearest {
                Some(((_, _, p), path)) => {
                    assert_eq!(ids(&body["path"]["edges"]), *path, "{why} to {target}");
                    assert_eq!(position(&body["position"]), *p, "{why} to {target}");
                }
                None => assert_eq!(body["path"], Json::Null, "{why} to {target}"),
            }
        }
    }
}
