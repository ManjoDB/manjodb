// Puts one fault at a time into a copy of the engine, and sees whether the short
// comparison (crates/manjo-faults/tests/compare.rs) finds it, and how small the
// history gets. A comparison that finds nothing proves nothing until this has run.
//
//   node tools/plant-faults.mjs [folder] [name-of-a-fault | file, such as paths.rs | 1/2 | 2/2]
//
// It takes about half a minute for each fault. `1/2` does every second one, so that
// two runs with a folder each share the work.

import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, readdirSync, readFileSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const READ = 'crates/manjo-engine/src/read.rs';
const PLAN = 'crates/manjo-engine/src/plan.rs';
const WRITE = 'crates/manjo-engine/src/write.rs';
const FIND = 'crates/manjo-engine/src/find.rs';
const PATHS = 'crates/manjo-engine/src/paths.rs';
const MEET = 'crates/manjo-engine/src/paths/meet.rs';
const SYNC = 'crates/manjo-engine/src/sync.rs';
const VALUE = 'crates/manjo-engine/src/value.rs';
const GRAPH = 'crates/manjo-graph/src/graph.rs';
const REQUESTS = 'crates/manjo-graph/src/graph/requests.rs';
const MIGRATE = 'crates/manjo-graph/src/graph/migrate.rs';
const COPY = 'crates/manjo-graph/src/copy.rs';
const PAGE = 'crates/manjo-engine/src/page.rs';

// Name, file, what is there, and what is put in its place. Line breaks and spaces do
// not matter. Faults that only make something slower, or change a budget, are not
// here, because the comparison cannot see them.
// Its graphs are too thin for two mistakes of the search from both ends: to take a later
// edge near the target, or a later path where the two sides meet. The test
// `one_path_is_the_one_that_reach_names` of the engine finds those.
export const FAULTS = [
  ['repeats the last row of a page', READ, 'None if same => Ok(true),', ''],
  ['stops after the first row of the next page', READ, 'None if same => Ok(true),', 'None if same => Ok(false),'],
  ['follows an edge to a node of another type', READ, 'if !expand.sure {', 'if false {'],
  ['trusts the schema when only one end fits', PLAN, 'reached.all(|to| to == far)', 'reached.any(|to| to == far)'],
  ['tells 1 from 1.0 in distinct', READ, 'encode_value(&whole(value), &mut bytes)', 'encode_value(value, &mut bytes)'],
  ['does not find a float by an integer', PLAN, '(Kind::Float, Value::Int(int)) => exact_float(*int).map(Value::Float),', '(Kind::Float, Value::Int(_)) => None,'],
  ['takes unknown for true under not', VALUE, 'Expr::Not(inner) => !self.truth(inner)?,', 'Expr::Not(inner) => Truth::from(!self.truth(inner)?.is_true()),'],
  ['commits a dry run', GRAPH, 'kept = Some(done);', 'kept = Some(done); if true { return Ok(Done::Now(())); }'],
  ['counts what ends as it began', GRAPH, 'if after == *before { continue; }', ''],
  ['misses a repeated value on an older node', GRAPH, 'if holder? != id {', 'if holder? > id {'],
  ['leaves an index entry of a removed node', GRAPH, 'for (index, value, _) in self.schema.rules.entries(&record) {', 'for (index, value, _) in self.schema.rules.entries(&record).into_iter().skip(1) {'],
  ['answers another request from an old receipt', REQUESTS, 'if found.fingerprint != request.fingerprint =>', 'if found.fingerprint.len() != request.fingerprint.len() =>'],
  ['uses IDs again', GRAPH, 'if number(self.write, name)? != next {', 'if false {'],
  ['makes a commit out of nothing', GRAPH, 'if !changes.is_empty() {', 'if true {'],
  ['lets a requirement pass that is unknown', WRITE, 'if !truth.is_true() {', 'if truth == manjo_core::Truth::False {'],
  ['blames the first step that touched an object', WRITE, 'changed.map_err(|error| self.failed(error))?; self.last.insert(element, self.span);', 'changed.map_err(|error| self.failed(error))?; self.last.entry(element).or_insert(self.span);'],
  ['takes the later of two shortest paths', PATHS, 'next.min().and_then(', 'next.max().and_then('],
  ['cuts the nearest before they are in order', PATHS, 'by_depth[..=last].iter().sum()', 'nearest.max(last)'],
  ['counts only up to three', PATHS, 'body["total"] = json!(total);', 'body["total"] = json!(total.min(3));'],
  ['where two searches meet, prefers `finish`', MEET, 'for end in 0..2 {', 'for end in [1, 0] {'],
  ['rules out every longer path', MEET, 'if gone + left == request.max_depth { self.complete = false;', 'if gone + left == request.max_depth {'],
  ['prefers `finish` to a step at the same depth', PATHS, 'target[0].or(target[1])', 'target[1].or(target[0])'],
  ['calls a search complete that was stopped', PATHS, 'self.complete = open.is_empty();', 'self.complete = true;'],
  ['takes an edge whose condition is unknown', PATHS, 'Ok(scope.truth(&condition.expr)?.is_true())', 'Ok(scope.truth(&condition.expr)? != manjo_core::Truth::False)'],
  ['tests an edge by the condition for another type', PATHS, 'self.passes(request, begin + n, edge)?', 'self.passes(request, begin, edge)?'],
  ['finds a node by words of two lines', FIND, 'for line in value.lines() {', 'for line in [value.as_str()] {'],
  ['takes a longer name for a better match', FIND, 'let length = line.chars().count();', 'let length = usize::MAX - line.chars().count();'],
  ['runs a request again after its receipt is gone', REQUESTS, 'if expired(&request.id, number(read, "receipt_floor")?) {', 'if false {'],
  ['forgets that it said a request never happened', REQUESTS, 'sum::put(write, &Key::Receipt(request.id).encode(), &fence.encode())?;', 'let _ = fence.encode();'],
  ['lets a clock that jumped ahead remove receipts', REQUESTS, 'newest(read, oldest, now)?.saturating_sub(windows.receipts)', 'now.saturating_sub(windows.receipts)'],
  ['removes receipts and does not say so', REQUESTS, 'sum::put(write, &super::meta("receipt_floor"), &encode_number(cutoff))?;', 'let _ = cutoff;'],
  ['takes a request from the future', WRITE, 'made if made > now.saturating_add(AHEAD) => {', 'made if made == u64::MAX => { let _ = AHEAD;'],
  ['keeps the values of a dropped property', MIGRATE, 'properties.remove(&dropped);', 'let _ = (&properties, &dropped);'],
  ['forgets to adopt undeclared values', MIGRATE, 'properties.insert(PropertyKey::Declared(property), value);', 'let _ = (property, value);'],
  ['keeps edges of an endpoint pair that is gone', MIGRATE, 'accept(step, &losing)?; self.remove(of, &losing, &progress.meter) } Change::DropProperty', 'accept(step, &losing)?; Ok(()) } Change::DropProperty'],
  ['gives lost IDs to other objects after a restore', COPY, 'next.checked_add(AHEAD)', 'next.checked_add(AHEAD - AHEAD)'],
  ['goes on with a cursor from before a restore', PAGE, 'bytes.extend(timeline);', 'let _ = timeline;'],
  ['keeps the history of a backup', COPY, 'sum::put(write, bytes, &[EMPTY, &timeline].concat())', '{ let _ = timeline; Ok(write.put(bytes, sealed)?) }'],
  ['leaves the receipts out of a backup', COPY, 'Key::Log(_) => {}', 'Key::Log(_) | Key::Receipt(_) => {}'],
  ['keeps the properties that a row does not have', SYNC, 'if old.properties.get(name) != value {', 'if value.is_some() && old.properties.get(name) != value {'],
  ['takes an edge with other properties for the same', SYNC, 'let same = there.get_mut(&record.encode());', 'let same = there.values_mut().find(|all| !all.is_empty());'],
  ['keeps the last of equal edges', SYNC, 'and_then(VecDeque::pop_front)', 'and_then(VecDeque::pop_back)'],
  ['removes edges between types that were not named', SYNC, 'if self.gone.contains(&edge) || !self.is(neighbor, list.to.type_id)? {', 'if self.gone.contains(&edge) {'],
  ['removes others without being asked', SYNC, 'Ok(if others { rest } else { Vec::new() })', 'Ok(rest)'],
  ['forgets nodes that no row names', SYNC, 'if named.contains(&list.key.bytes(&node.properties)) {', 'if named.is_empty() || named.contains(&list.key.bytes(&node.properties)) {'],
  ['removes edges that the request does not name', SYNC, 'self.tx.remove_node(id, false)', 'self.tx.remove_node(id, true)'],
  ['finds no end among the new nodes', SYNC, 'self.tx.find(key.property, value)?,', 'self.before.find(key.property, value)?.into_iter().collect(),'],
  ['counts only one page', READ, 'if let Some(counted) = self.counted.as_mut().filter(|_| !read.distinct) { *counted += 1;', 'if let Some(counted) = self.counted.as_mut().filter(|_| !read.distinct) { *counted = (*counted + 1).min(read.limit.into());'],
  ['counts equal rows of distinct twice', READ, 'if !self.seen.insert(form) {', 'if !self.seen.insert(form) && self.counted.is_none() {'],
  ['leaves out a shown property that is missing', PATHS, 'properties.get(&key).map_or(Json::Null, value_to_json)', 'properties.get(&key).map_or(json!(0), value_to_json)'],
  ['says that a restored log goes back to the beginning', COPY, 'if name == "log_floor" => {', 'if name == "log_floor" && next == 0 => {'],
];

/** A pattern for the same tokens with any space between them. */
function loosely(text) {
  const tokens = text.match(/\w+|[^\w\s]/g).map((token) => token.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  return new RegExp(tokens.join('\\s*'), 'g');
}

function main() {
  const root = fileURLToPath(new URL('..', import.meta.url));
  const [given = join(root, 'target', 'planted'), only] = process.argv.slice(2);
  // The comparison runs in the copy, where a relative folder would be another one.
  const folder = resolve(given);
  const copy = join(folder, 'src');
  rmSync(copy, { recursive: true, force: true });
  mkdirSync(copy, { recursive: true });
  for (const part of ['crates', 'spec', 'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml']) {
    cpSync(join(root, part), join(copy, part), { recursive: true });
  }
  // A copy can keep the dates of its files. Cargo would then take what an earlier run
  // built, with its last fault in it.
  const now = new Date();
  for (const entry of readdirSync(copy, { recursive: true, withFileTypes: true })) {
    if (entry.isFile()) utimesSync(join(entry.parentPath, entry.name), now, now);
  }
  const crash = (...args) =>
    spawnSync('cargo', ['run', '-q', '--release', '-p', 'manjo-faults', '--target-dir', join(folder, 'target'), '--bin', 'crash', '--', ...args], {
      cwd: copy,
      encoding: 'utf8',
      maxBuffer: 1 << 28,
      windowsHide: true,
    });
  const short = ['compare', '--histories', '400', '--steps', '80', '--seed', '1', '--seconds', '600'];

  const clean = crash(...short, '--folder', join(folder, 'clean'));
  if (clean.status !== 0) throw new Error(`the engine fails without a fault; see ${join(folder, 'clean')}\n${clean.stderr}`);
  let [found, small] = [0, 0];
  const [, part, parts] = only?.match(/^(\d)\/(\d)$/) ?? [];
  const faults = FAULTS.filter(([name, file], n) => !only || name === only || file.endsWith(`/${only}`) || (parts && n % parts === part - 1));
  for (const [name, file, from, to] of faults) {
    const path = join(copy, file);
    const before = readFileSync(path, 'utf8');
    const count = before.match(loosely(from))?.length ?? 0;
    if (count !== 1) throw new Error(`"${name}" fits ${count} places in ${file}`);
    writeFileSync(path, before.replace(loosely(from), () => to));
    const kept = join(folder, 'failures', name.replaceAll(/\W+/g, '-'));
    const run = crash(...short, '--folder', kept);
    writeFileSync(path, before);
    if (run.stderr.includes('could not compile')) throw new Error(`"${name}" does not build:\n${run.stderr}`);
    if (run.status === 0) {
      console.log(`missed | ${name}`);
      continue;
    }
    const steps = JSON.parse(readFileSync(join(kept, 'history.json'), 'utf8')).steps.length;
    found += 1;
    small += steps <= 5 ? 1 : 0;
    console.log(`found  | ${name} | ${steps} steps`);
  }
  console.log(`${found} of ${faults.length} found, ${small} of them in at most 5 steps`);
  if (found < faults.length) process.exitCode = 1;
}

main();
