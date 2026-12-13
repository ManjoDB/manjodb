// Pure rule check over the Nx project graph. Covers Rust edges, which ESLint cannot see.
export function findConfigProblems(nxJson) {
  if (nxJson.pluginsConfig?.['@nx/js']?.analyzeSourceFiles === true) return [];
  return ['nx.json: set pluginsConfig["@nx/js"].analyzeSourceFiles to true, or TypeScript imports are missing from the graph'];
}

export function findViolations(graph, constraints) {
  const violations = [];
  for (const [source, edges] of Object.entries(graph.dependencies)) {
    const node = graph.nodes[source];
    if (!node) continue;
    const tags = node.data.tags ?? [];
    const rules = constraints.filter((c) => tags.includes(c.sourceTag));
    if (rules.length === 0) {
      violations.push(`${source}: no seam rule for its tags [${tags.join(', ')}]`);
      continue;
    }
    for (const edge of edges) {
      // An implicit edge declares a dependency on a built artifact, which may cross seams.
      if (edge.type === 'implicit') continue;
      const target = graph.nodes[edge.target];
      if (!target) continue;
      for (const rule of rules) {
        const allowed = rule.onlyDependOnLibsWithTags;
        if (!allowed.includes('*') && !(target.data.tags ?? []).some((tag) => allowed.includes(tag))) {
          violations.push(`${source} (${rule.sourceTag}) must not depend on ${edge.target}`);
        }
      }
    }
  }
  return violations;
}
