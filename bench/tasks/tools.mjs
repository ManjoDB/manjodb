// The interface of mql.mjs on top of the five tools for agents (`manjo mcp`).
//
// So the reference tasks show that each question can be answered through the
// tools, as they are: with their smaller limits, and with what they leave out.
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';

/** The most rows that fit into an answer for an agent, for the longest rows here. */
const PAGE = 200;
/** More pages than an agent would fetch for one question. */
const PAGES = 20;

/** The names of the columns, by the rule of RFC-0002 §5.2. */
const columnsOf = (mql) =>
  mql.match(/^show\s+(?:distinct\s+)?(.+)$/m)[1].split(',').map((field) => field.trim().replace(/\._?/, '_'));

/** One `manjo mcp` process on one database. `Refused` is thrown for what a limit cuts. */
export async function openTools(program, folder, Refused) {
  const child = spawn(program, ['mcp', '--data-dir', folder], { stdio: ['pipe', 'pipe', 'inherit'] });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const db = { requests: 0, closed: new Promise((end) => child.once('exit', end)) };
  let last = 0;
  const send = (message) => child.stdin.write(JSON.stringify({ jsonrpc: '2.0', ...message }) + '\n');
  const ask = async (method, params) => {
    send({ id: ++last, method, params });
    const { value, done } = await lines.next();
    if (done) throw new Error('the server stopped');
    const { id, result, error } = JSON.parse(value);
    if (error || id !== last) throw new Error(`${method}: ${value}`);
    return result;
  };
  const call = async (name, given) => {
    const result = await ask('tools/call', { name, arguments: given });
    if (!result.isError) return result.structuredContent;
    const { error } = JSON.parse(result.content[0].text);
    // It found nothing yet, and can go on.
    if (error.cursor) return { rows: [], has_more: true, cursor: error.cursor };
    throw ['budget_exceeded', 'deadline_exceeded'].includes(error.name) ? new Refused(error.message) : new Error(error.message);
  };
  /** A path as the IDs of its edges. */
  const edges = (path) => path && { edges: path.parts.filter((part) => part.edge).map((part) => part.edge) };

  await ask('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'tasks', version: '1' } });
  send({ method: 'notifications/initialized' });
  return Object.assign(db, {
    async query(text, params = {}) {
      db.requests += 1;
      const names = columnsOf(text);
      // `distinct` has no next page.
      const mql = text.includes('show distinct') ? text : text.replace(/\ntake \d+$/, '') + `\ntake ${PAGE}`;
      const rows = [];
      for (let cursor, pages = 1; ; pages++) {
        const page = await call('run_read_query', cursor
          ? { mql: `${mql} after $page`, params: { ...params, page: cursor } }
          : { mql, params });
        for (const row of page.rows) rows.push(names.map((name) => row[name]));
        if (!page.has_more) return rows;
        if (pages >= PAGES) throw new Refused(`more than ${rows.length} rows, in ${pages} pages`);
        if (!page.cursor) throw new Refused(page.hint);
        cursor = page.cursor;
      }
    },
    async reach({ nearest, ...request }) {
      db.requests += 1;
      // The tool always counts, and shows at least one.
      if (nearest === 0) return { results: [], total: (await call('reach', { ...request, limit: 1 })).total };
      const found = await call('reach', { ...request, limit: 1000, with_paths: true });
      const cut = found.truncated ? await call('reach', { ...request, limit: 1000 }) : found;
      if (cut.truncated) throw new Refused(cut.hint);
      const nodes = Object.fromEntries(cut.results.map(({ node, type, properties }) => [node, { type, properties }]));
      // Without paths more results fit, so they are missing only for a task that needs them.
      const missing = { get edges() { throw new Refused(found.hint); } };
      const results = cut.results.map((one) => ({ ...one, path: edges(one.path) ?? missing }));
      return { results, objects: { nodes } };
    },
    async shortestPath(request) {
      db.requests += 1;
      return { path: edges((await call('shortest_path', request)).path) };
    },
    close: () => child.stdin.end(),
  });
}
