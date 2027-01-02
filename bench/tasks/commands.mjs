// The interface of mql.mjs on top of the commands: each question starts `manjo` once.
import { execFile } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { promisify } from 'node:util';

/** Runs `manjo`, and gives what it prints. */
export async function manjo(program, ...args) {
  const { stdout } = await promisify(execFile)(program, args, { maxBuffer: 1 << 28, windowsHide: true });
  return stdout;
}

const place = ({ id, type, key, value }) => id ?? `${type}.${key}=${value}`;
const hop = (name, { direction, types, where }) => [name, `${direction}:${types.join(',')}`, ...(where ? ['--where', where] : [])];
const given = (params) => Object.entries(params).flatMap(([name, value]) => ['--param', `${name}=${value}`]);

/** A path request as options. A field without one is a mistake here. */
function options({ start, target, steps, finish, max_depth, max_nodes, nearest, min_depth, include_start, ends_at, show = {}, params = {}, ...rest }) {
  const unknown = Object.keys(rest);
  if (unknown.length) throw new Error(`no option for ${unknown}`);
  const shown = [show.nodes, show.edges].flatMap((all = {}) =>
    Object.entries(all).flatMap(([type, names]) => names.map((name) => `${type}.${name}`)));
  return [
    ...['--start', place(start), '--max-depth', `${max_depth}`],
    ...steps.flatMap((step) => hop('--step', step)),
    ...(finish ? hop('--finish', finish) : []),
    ...(target ? ['--target', place(target)] : []),
    ...(max_nodes === undefined ? [] : ['--max-nodes', `${max_nodes}`]),
    ...(nearest === undefined ? [] : ['--nearest', `${nearest}`]),
    ...(min_depth === undefined ? [] : ['--min-depth', `${min_depth}`]),
    ...(include_start ? ['--include-start'] : []),
    ...(ends_at ? ['--ends-at', ends_at.join(',')] : []),
    ...(shown.length ? ['--show', shown.join(',')] : []),
    ...given(params),
  ];
}

export function openCommands(program, database) {
  const folder = mkdtempSync(join(tmpdir(), 'manjo-commands-'));
  const file = join(folder, 'query.manjoql');
  const ask = async (...args) => JSON.parse(await manjo(program, ...args, '--data-dir', database, '--format', 'json'));
  const db = { requests: 0 };
  return Object.assign(db, {
    async query(text, params = {}) {
      const rows = [];
      for (let cursor = null; ; ) {
        db.requests += 1;
        writeFileSync(file, cursor ? `${text} after $page` : text);
        const page = await ask('run', file, ...given(cursor ? { ...params, page: cursor } : params));
        rows.push(...page.rows.map((row) => page.columns.map(({ name }) => row[name])));
        cursor = page.page.cursor;
        if (!page.page.has_more) return rows;
        if (!cursor) throw new Error('there are more rows, and no way to fetch them');
      }
    },
    reach: (request) => ((db.requests += 1), ask('reach', ...options(request))),
    shortestPath: (request) => ((db.requests += 1), ask('shortest-path', ...options(request))),
    close: () => rmSync(folder, { recursive: true }),
  });
}
