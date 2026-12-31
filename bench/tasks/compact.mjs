// The data that expected.mjs works on, for a set of 10 million records: numbers in
// flat arrays instead of an object for each record. It gives the same as `load` there.
import { generate } from '../datasets/generate.mjs';

/** Grows by doubling. */
class Column {
  constructor(Type, size = 1 << 20) {
    this.data = new Type(size);
  }
  set(at, value) {
    if (at >= this.data.length) {
      const larger = new this.data.constructor(this.data.length * 2);
      larger.set(this.data);
      this.data = larger;
    }
    this.data[at] = value;
  }
}

export function loadCompact(app, scale) {
  const nodes = new Map();
  const byKey = new Map();
  const [types, texts] = [[], []];
  const number = (list, text) => {
    const at = list.indexOf(text);
    return at < 0 ? list.push(text) - 1 : at;
  };
  // Edge n is at place n. Place 0 stays empty.
  const [of, from, to] = [new Column(Uint8Array), new Column(Uint32Array), new Column(Uint32Array)];
  /** For each property which edges have it, and its numbers or the places of its texts. */
  const columns = new Map();
  let count = 0;
  generate(app, scale, (line) => {
    const { node, edge, type, from: start, to: end, properties = {} } = JSON.parse(line);
    if (node) {
      nodes.set(node, { id: node, type, ...properties });
      byKey.set(`${type} ${properties.key}`, node);
    } else if (edge) {
      const at = Number(edge);
      count = Math.max(count, at + 1);
      of.set(at, number(types, type) + 1);
      from.set(at, Number(start));
      to.set(at, Number(end));
      for (const [name, value] of Object.entries(properties)) {
        if (!columns.has(name)) columns.set(name, { text: typeof value === 'string', has: new Column(Uint8Array), column: new Column(Float64Array) });
        const { text, has, column } = columns.get(name);
        has.set(at, 1);
        column.set(at, text ? number(texts, value) : value);
      }
    }
  });

  const most = nodes.size + 2;
  /** The edges of each node, one node after the other. */
  const lists = (ends) => {
    const first = new Uint32Array(most + 1);
    for (let at = 1; at < count; at++) if (of.data[at]) first[ends[at] + 1] += 1;
    for (let at = 1; at <= most; at++) first[at] += first[at - 1];
    const next = first.slice();
    const all = new Uint32Array(count);
    for (let at = 1; at < count; at++) if (of.data[at]) all[next[ends[at]]++] = at;
    return { first, all };
  };
  const [outs, ins] = [lists(from.data), lists(to.data)];

  const record = (at) => {
    const edge = { id: `${at}`, type: types[of.data[at] - 1], from: `${from.data[at]}`, to: `${to.data[at]}` };
    for (const [name, { text, has, column }] of columns) {
      if (has.data[at]) edge[name] = text ? texts[column.data[at]] : column.data[at];
    }
    return edge;
  };
  const list = ({ first, all }, type, id) => {
    const found = [];
    const [wanted, node] = [types.indexOf(type) + 1, Number(id)];
    if (!wanted || !node) return found;
    for (let at = first[node]; at < first[node + 1]; at++) if (of.data[all[at]] === wanted) found.push(record(all[at]));
    return found;
  };
  return {
    nodes,
    edges: { get: (id) => (of.data[Number(id)] ? record(Number(id)) : undefined) },
    id: (type, key) => byKey.get(`${type} ${key}`),
    key: (id) => nodes.get(id).key,
    ofType: (type) => [...nodes.values()].filter((node) => node.type === type),
    /** All of a type, which are never there at the same time. */
    edgesOf: (type) => ({
      filter(keep) {
        const found = [];
        for (let at = 1; at < count; at++) {
          if (types[of.data[at] - 1] !== type) continue;
          const edge = record(at);
          if (keep(edge)) found.push(edge);
        }
        return found;
      },
    }),
    out: (type, id) => list(outs, type, id),
    in: (type, id) => list(ins, type, id),
  };
}
