// The SQL and Cypher versions of the task set, checked on real engines.
//
//   node spec/corpus/tasks/compare/compare.mjs sql                checks on SQLite
//   node spec/corpus/tasks/compare/compare.mjs cypher             checks on a throwaway Neo4j
//   node spec/corpus/tasks/compare/compare.mjs fixtures <folder>  writes what a participant loads
//   node spec/corpus/tasks/compare/compare.mjs prompts <folder>   writes what a model is sent
//   node spec/corpus/tasks/compare/compare.mjs score <folder>     scores <model>/<sql|cypher>/<task>[.2|.3].txt
//
// The data comes from the same files as the MQL tasks, so the three cannot drift.
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

const here = (path) => new URL(path, import.meta.url);
const text = (path) => readFileSync(here(path), 'utf8');
const json = (path) => JSON.parse(text(path));

const DATA = {
  reference: '../../reference/data.jsonl',
  d1: '../d1.data.jsonl',
  d2: '../d2.data.jsonl',
};

const TABLES = {
  User: 'users', Company: 'companies', KNOWS: 'knows', WORKS_AT: 'works_at',
  Service: 'services', Team: 'teams', DEPENDS_ON: 'depends_on', OWNS: 'owns',
  Dataset: 'datasets', Job: 'jobs', Dashboard: 'dashboards', Run: 'runs',
  READS: 'reads', WRITES: 'writes', USES: 'uses', EXECUTES: 'executes',
};

const rowsOf = (fixture) =>
  text(DATA[fixture]).trim().split('\n').slice(1).map((line) => JSON.parse(line));

/** IDs are integers on these engines; every other parameter is as given. */
const parameters = (params) =>
  Object.fromEntries(
    Object.entries(params).map(([name, value]) => [name, /^\d+$/.test(value) ? Number(value) : value]),
  );

/** Rows as a multiset, with IDs and numbers written the same way. */
const sorted = (rows) =>
  rows.map((row) => JSON.stringify(row.map((v) => (v === null || v === undefined ? null : String(v))))).sort();
const same = (a, b) => JSON.stringify(sorted(a)) === JSON.stringify(sorted(b));

const statements = (document) => (Array.isArray(document) ? document : [document]);

/** The statements that load one fixture's data into its tables. */
function inserts(fixture) {
  const literal = (value) => (typeof value === 'string' ? `'${value.replaceAll("'", "''")}'` : String(value));
  return rowsOf(fixture).map((row) => {
    const ends = row.edge ? { from_id: Number(row.from), to_id: Number(row.to) } : {};
    const columns = { id: Number(row.node ?? row.edge), ...ends, ...row.properties };
    const names = Object.keys(columns).join(', ');
    return `insert into ${TABLES[row.type]} (${names}) values (${Object.values(columns).map(literal).join(', ')});`;
  });
}

function sqlFixture(fixture) {
  const lines = [text(`sql/${fixture}.sql`).trim(), ...inserts(fixture)];
  // Nodes share one ID range in MQL. A new user takes an ID that no node has had.
  if (fixture === 'reference') {
    const { next_node_id: next } = JSON.parse(text(DATA[fixture]).split('\n')[0]);
    lines.push(`update sqlite_sequence set seq = ${next - 1} where name = 'users';`);
  }
  return lines.join('\n') + '\n';
}

/** One Cypher statement for each node and edge. */
function cypherFixture(fixture) {
  const rows = rowsOf(fixture);
  const properties = (row) =>
    Object.entries({ id: Number(row.node ?? row.edge), ...row.properties })
      .map(([name, value]) => `${name}: ${JSON.stringify(value)}`)
      .join(', ');
  return rows.map((row) =>
    row.node
      ? `CREATE (:${row.type} {${properties(row)}})`
      : `MATCH (a {id: ${Number(row.from)}}), (b {id: ${Number(row.to)}}) CREATE (a)-[:${row.type} {${properties(row)}}]->(b)`,
  );
}

/**
 * Runs every task of one language on an engine. `engine.fresh(fixture)` gives a
 * database with `query(source, params)`, `write(statements, params)` (all or
 * nothing, returns whether it succeeded), and `dump()`.
 */
async function check(language, engine) {
  const { tasks } = json('../tasks.json');
  const queries = json('queries.json');
  const problems = [];
  const skipped = [];
  for (const task of tasks) {
    const entry = queries[task.id]?.[language];
    if (!entry) {
      problems.push(`${task.id}: no ${language} version`);
      continue;
    }
    if (entry.needs && !(await engine.supports(entry.needs))) {
      skipped.push(`${task.id}: needs ${entry.needs}`);
      continue;
    }
    try {
      for (const [index, { params, expect }] of task.checks.entries()) {
        const db = await engine.fresh(task.fixture);
        const given = parameters(params);
        if (entry.then) {
          await db.write(statements(entry.reference), given);
          const found = await db.query(entry.then, {});
          if (!same(found, expect)) problems.push(`${task.id}: after the write, ${JSON.stringify(found)}`);
        } else if (task.kind === 'write') {
          const before = await db.dump();
          const succeeded = await db.write(statements(entry.reference), given);
          if (succeeded !== entry.succeeds[index]) problems.push(`${task.id}: check ${index} succeeded: ${succeeded}`);
          if (!succeeded && (await db.dump()) !== before) problems.push(`${task.id}: a failed write changed data`);
          if (succeeded) {
            const found = await db.query(entry.after.query, {});
            if (!same(found, entry.after.rows)) problems.push(`${task.id}: after the write, ${JSON.stringify(found)}`);
          }
        } else {
          const found = await db.query(entry.reference, given);
          if (!same(found, expect)) problems.push(`${task.id}: gives ${JSON.stringify(found)}`);
          if (entry.given) {
            const broken = await (await engine.fresh(task.fixture)).query(entry.given, given).catch(() => null);
            if (broken && same(broken, expect)) problems.push(`${task.id}: the given query is already right`);
          }
        }
      }
    } catch (error) {
      problems.push(`${task.id}: ${error.message}`);
    }
  }
  return { tasks: tasks.length, problems, skipped };
}

async function sqlite() {
  const { DatabaseSync } = await import('node:sqlite');
  const engine = {
    lastError: null,
    supports: async () => true,
    fresh: async (fixture) => {
      const db = new DatabaseSync(':memory:');
      db.exec('pragma foreign_keys = on;');
      db.exec(sqlFixture(fixture));
      const prepare = (source, params) => {
        const statement = db.prepare(source);
        statement.setAllowUnknownNamedParameters(true);
        statement.setReturnArrays(true);
        const named = /:[a-z_]/i.test(source) ? [params] : [];
        return { all: () => statement.all(...named), run: () => statement.run(...named) };
      };
      return {
        query: async (source, params) => prepare(source, params).all(),
        write: async (list, params) => {
          db.exec('begin');
          try {
            for (const source of list) prepare(source, params).run();
            db.exec('commit');
            return true;
          } catch (error) {
            db.exec('rollback');
            engine.lastError = error.message;
            // Only a broken constraint is the failure a task asks for.
            if (!/constraint/i.test(error.message)) throw error;
            return false;
          }
        },
        dump: async () =>
          JSON.stringify(
            db.prepare("select name from sqlite_master where type = 'table' order by name").all()
              .map(({ name }) => db.prepare(`select * from ${name}`).all()),
          ),
      };
    },
  };
  return engine;
}

/** A Neo4j on this machine that may be emptied, through the HTTP Query API. */
function neo4j() {
  const url = new URL(process.env.NEO4J_URL ?? 'http://localhost:7474');
  if (!['localhost', '127.0.0.1', '[::1]'].includes(url.hostname)) {
    throw new Error('the check deletes all data, so it runs only against a local server');
  }
  if (process.env.NEO4J_THROWAWAY !== 'yes') {
    throw new Error('the check deletes all data; set NEO4J_THROWAWAY=yes to agree');
  }
  const password = process.env.NEO4J_PASSWORD;
  const headers = { 'content-type': 'application/json', accept: 'application/json' };
  if (password) headers.authorization = `Basic ${Buffer.from(`neo4j:${password}`).toString('base64')}`;
  const run = async (statement, params = {}) => {
    const response = await fetch(new URL('/db/neo4j/query/v2', url), {
      method: 'POST',
      headers,
      body: JSON.stringify({ statement, parameters: params }),
    });
    const body = await response.json();
    if (body.errors?.length) {
      const error = new Error(body.errors[0].message);
      error.code = body.errors[0].code;
      throw error;
    }
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    return body.data.values;
  };
  const constraint = 'CREATE CONSTRAINT user_name IF NOT EXISTS FOR (u:User) REQUIRE u.name IS NOT NULL';
  const engine = {
    lastError: null,
    supports: async () =>
      run(constraint).then(
        () => true,
        () => false,
      ),
    fresh: async (fixture) => {
      await run('MATCH (n) DETACH DELETE n');
      for (const statement of cypherFixture(fixture)) await run(statement);
      const dump = async () =>
        JSON.stringify([
          sorted(await run('MATCH (n) RETURN labels(n), properties(n)')),
          sorted(await run('MATCH (a)-[r]->(b) RETURN type(r), a.id, b.id, properties(r)')),
        ]);
      return {
        query: run,
        // Each Cypher document is one statement, which is one transaction.
        write: async (list, params) => {
          try {
            for (const statement of list) await run(statement, params);
            return true;
          } catch (error) {
            if (!/ArithmeticError|ArgumentError|Constraint|EntityNotFound|SemanticError|StatementError/i.test(error.code ?? '')) throw error;
            engine.lastError = error.message;
            return false;
          }
        },
        dump,
      };
    },
  };
  return engine;
}

const ATTEMPTS = 3;

/** The first fenced block, or the whole text. */
const fenced = (answer) => (/```[^\n]*\n([\s\S]*?)```/.exec(answer)?.[1] ?? answer).trim();

/** Statements split at semicolons outside strings, without transaction words. */
const split = (document) =>
  document
    .split(/;(?=(?:[^']*'[^']*')*[^']*$)/)
    .map((statement) => statement.trim())
    .filter((statement) => statement && !/^(begin|commit|rollback)( transaction)?$/i.test(statement));

/** Whether an answer is right, and what the engine said if it refused it. */
async function judge(language, engine, task, entry, answer) {
  const document = fenced(answer);
  if (task.kind === 'predict') {
    try {
      const rows = JSON.parse(document.slice(document.indexOf('['), document.lastIndexOf(']') + 1));
      return { correct: same(rows, task.checks[0].expect), feedback: null };
    } catch {
      return { correct: false, feedback: 'not a JSON array of rows' };
    }
  }
  const reference = language === 'sql' ? split(document) : document.replace(/;\s*$/, '');
  let correct = true;
  let feedback = null;
  for (const [index, { params, expect }] of task.checks.entries()) {
    try {
      const db = await engine.fresh(task.fixture);
      if (task.kind !== 'write') {
        const query = Array.isArray(reference) ? reference.join(';') : reference;
        correct &&= same(await db.query(query, parameters(params)), expect);
        continue;
      }
      const before = await db.dump();
      const succeeded = await db.write(statements(reference), parameters(params));
      if (succeeded !== entry.succeeds[index]) {
        correct = false;
        if (!succeeded) feedback = engine.lastError;
      } else if (succeeded) {
        correct &&= same(await db.query(entry.after.query, {}), entry.after.rows);
      } else {
        correct &&= (await db.dump()) === before;
      }
    } catch (error) {
      correct = false;
      feedback = error.message;
    }
  }
  return { correct, feedback };
}

/** One report for each model and language under `directory`. */
export async function scoreResponses(directory) {
  const { tasks } = json('../tasks.json');
  const queries = json('queries.json');
  const folders = (path) =>
    readdirSync(path, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => entry.name).sort();
  const reports = [];
  for (const model of folders(directory)) {
    for (const language of folders(join(directory, model))) {
      if (language !== 'sql' && language !== 'cypher') throw new Error(`\`${language}\` is not a language`);
      const engine = language === 'sql' ? await sqlite() : neo4j();
      const results = {};
      for (const task of tasks) {
        const entry = queries[task.id][language];
        if (entry.needs && !(await engine.supports(entry.needs))) continue;
        let result = { answered: false };
        for (let attempt = 1; attempt <= ATTEMPTS; attempt++) {
          const path = join(directory, model, language, `${task.id}${attempt > 1 ? `.${attempt}` : ''}.txt`);
          if (!existsSync(path)) break;
          const verdict = await judge(language, engine, task, entry, readFileSync(path, 'utf8'));
          result = { answered: true, correct_first: result.correct_first ?? verdict.correct, attempts: attempt, ...verdict };
          if (verdict.correct) break;
        }
        results[task.id] = result;
      }
      const count = (key) => Object.values(results).filter((result) => result[key]).length;
      reports.push({
        model,
        condition: language,
        tasks: tasks.length,
        answered: count('answered'),
        correct_first: count('correct_first'),
        correct_in_loop: count('correct'),
        results,
      });
    }
  }
  return reports;
}

const SQL_NOTES = `Write SQL for SQLite. The statements of one answer that changes data run in one transaction: if any fails, none takes effect. To fail on purpose, insert a false value into \`require_true\`, where that table exists. \`changes()\` and \`last_insert_rowid()\` are available. Parameters are written \`:name\`.`;

const CYPHER_NOTES = `Write Cypher for Neo4j. Every node and relationship has an integer property \`id\`. The schema below lists the labels, relationship types, and properties; a property not marked optional exists on every node or relationship of its type. An answer that changes data is one statement. Parameters are written \`$name\`.`;

const SCHEMAS = {
  reference: '../../reference/schema.json',
  d1: '../../schemas/d1-dependency-impact.json',
  d2: '../../schemas/d2-data-lineage.json',
};

/** Writes `<directory>/<sql|cypher>/<task>.md`. */
export async function writePrompts(directory) {
  const { tasks } = json('../tasks.json');
  const queries = json('queries.json');
  for (const language of ['sql', 'cypher']) {
    mkdirSync(join(directory, language), { recursive: true });
    for (const task of tasks) {
      const entry = queries[task.id][language];
      const tag = language;
      const block = (document) => `\n\`\`\`${tag}\n${statements(document).join(';\n')}\n\`\`\`\n`;
      const schema =
        language === 'sql'
          ? `\`\`\`sql\n${text(`sql/${task.fixture}.sql`).trim()}\n\`\`\``
          : `\`\`\`json\n${text(SCHEMAS[task.fixture]).trim()}\n\`\`\``;
      let out = `${language === 'sql' ? SQL_NOTES : CYPHER_NOTES}\n\n## Schema\n\n${schema}\n\n## Task\n\n${task.prompt}\n`;
      if (task.kind === 'predict') {
        const data = language === 'sql' ? inserts(task.fixture).join('\n') : cypherFixture(task.fixture).join(';\n');
        out += `\nThe data:\n${block(data)}${block(entry.reference)}${entry.then ? block(entry.then) : ''}`;
      } else if (entry.given) {
        out += block(entry.given);
      }
      const params = task.checks[0].params;
      if (Object.keys(params).length) out += `\nParameters of the request: \`${JSON.stringify(parameters(params))}\`\n`;
      out +=
        task.kind === 'predict'
          ? '\nAnswer with only a JSON array of rows, each an array of the values in column order. Use null for a missing value.\n'
          : '\nAnswer with only the statements, in one code block.\n';
      writeFileSync(join(directory, language, `${task.id}.md`), out);
    }
  }
}

export async function checkSql() {
  return check('sql', await sqlite());
}

async function main([command, folder]) {
  if (command === 'fixtures' && folder) {
    mkdirSync(folder, { recursive: true });
    for (const fixture of Object.keys(DATA)) {
      writeFileSync(join(folder, `${fixture}.sql`), sqlFixture(fixture));
      writeFileSync(join(folder, `${fixture}.cypher`), cypherFixture(fixture).join(';\n') + ';\n');
    }
    console.log(`fixtures in ${folder}`);
    return;
  }
  if (command === 'prompts' && folder) {
    await writePrompts(folder);
    console.log(`prompts in ${folder}`);
    return;
  }
  if (command === 'score' && folder) {
    console.log(JSON.stringify(await scoreResponses(folder), null, 2));
    return;
  }
  if (command !== 'sql' && command !== 'cypher') {
    console.error('usage: compare.mjs sql | cypher | fixtures|prompts|score <folder>');
    process.exit(2);
  }
  const result = await check(command, command === 'sql' ? await sqlite() : neo4j());
  for (const line of result.skipped) console.log(`not checked: ${line}`);
  for (const line of result.problems) console.error(line);
  console.log(`${command}: ${result.tasks} tasks, ${result.problems.length} problems, ${result.skipped.length} not checked`);
  if (result.problems.length) process.exit(1);
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) await main(process.argv.slice(2));
