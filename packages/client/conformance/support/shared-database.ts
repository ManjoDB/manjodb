import type { Client, Parameters } from '../../src/index.ts';
import { chooseNewFolder, findSpecFile, readSpecFile, runManjo } from './program.ts';
import { toParameter } from './protocol-values.ts';
import { TestServer } from './test-server.ts';

interface SharedNode {
  node: string;
  type: string;
  properties?: Record<string, unknown>;
}

interface SharedEdge {
  edge: string;
  type: string;
  from: string;
  to: string;
  properties?: Record<string, unknown>;
}

/** Creates an empty database with a schema of the specification. */
export function createEmptyDatabase(schemaFile: string): string {
  const folder = chooseNewFolder();
  runManjo('init', '--data-dir', folder);
  runManjo('schema', 'push', findSpecFile(schemaFile), '--data-dir', folder);

  return folder;
}

/** Creates the database that the shared examples expect, with the same IDs. */
export async function createSharedDatabase(specFolder: string): Promise<string> {
  const folder = createEmptyDatabase(`${specFolder}/schema.json`);
  const { nodes, edges } = readObjects(`${specFolder}/data.jsonl`);
  await using server = await TestServer.start(folder);

  for (const node of nodes) {
    await addNode(server.client, node);
  }

  const typeOfNode = new Map(nodes.map((node) => [node.node, node.type]));
  for (const edge of edges) {
    await addEdge(server.client, edge, typeOfNode);
  }

  return folder;
}

function readObjects(dataFile: string): { nodes: SharedNode[]; edges: SharedEdge[] } {
  // The first line has the counters for new IDs, which follow from the objects.
  const [, ...lines] = readSpecFile(dataFile).trim().split('\n');
  const objects = lines.map((line) => JSON.parse(line));

  return {
    nodes: objects.filter((object) => object.node),
    edges: objects.filter((object) => object.edge),
  };
}

async function addNode(client: Client, node: SharedNode): Promise<void> {
  const { setLine, parameters } = describeProperties(node.properties);
  const receipt = await client.write(
    `write\n  add object: ${node.type}${setLine}\nend`,
    parameters,
  );

  checkId(receipt.created[0]!.id, node.node);
}

async function addEdge(
  client: Client,
  edge: SharedEdge,
  typeOfNode: Map<string, string>,
): Promise<void> {
  const { setLine, parameters } = describeProperties(edge.properties);
  const query = [
    'write',
    `  node source: ${typeOfNode.get(edge.from)} by _id = $source`,
    `  node target: ${typeOfNode.get(edge.to)} by _id = $target`,
    `  connect source through object: ${edge.type} to target${setLine}`,
    'end',
  ].join('\n');
  const allParameters = { ...parameters, source: edge.from, target: edge.to };

  let edgeId = await connectNodes(client, query, allParameters);
  // The examples leave out some IDs, so we use them up with edges that we remove again.
  while (Number(edgeId) < Number(edge.edge)) {
    await client.write(
      `write\n  edge object: ${edge.type} by _id = $id\n  remove edge object\nend`,
      { id: edgeId },
    );
    edgeId = await connectNodes(client, query, allParameters);
  }

  checkId(edgeId, edge.edge);
}

async function connectNodes(
  client: Client,
  query: string,
  parameters: Parameters,
): Promise<string> {
  const receipt = await client.write(query, parameters);

  return receipt.created[0]!.id;
}

function describeProperties(properties: Record<string, unknown> = {}): {
  setLine: string;
  parameters: Parameters;
} {
  const parameters: Parameters = {};
  const assignments: string[] = [];

  for (const [index, [name, value]] of Object.entries(properties).entries()) {
    parameters[`value${index}`] = toParameter(value);
    assignments.push(`object.\`${name}\` = $value${index}`);
  }

  const setLine = assignments.length > 0 ? `\n  set ${assignments.join(', ')}` : '';
  return { setLine, parameters };
}

function checkId(actualId: string, expectedId: string): void {
  if (actualId !== expectedId) {
    throw new Error(`the object ${expectedId} got the ID ${actualId}`);
  }
}
