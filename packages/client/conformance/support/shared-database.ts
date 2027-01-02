import { z } from 'zod';
import { type Client, type MqlQuery, type Parameters } from '../../src/index.ts';
import { chooseNewFolder, findSpecFile, readSpecFile, runManjo } from './program.ts';
import { parametersSchema } from './shared-examples.ts';
import { TestServer } from './test-server.ts';

const nodeSchema = z.object({
  node: z.string(),
  type: z.string(),
  properties: parametersSchema.default({}),
});

const edgeSchema = z.object({
  edge: z.string(),
  type: z.string(),
  from: z.string(),
  to: z.string(),
  properties: parametersSchema.default({}),
});

type SharedNode = z.output<typeof nodeSchema>;
type SharedEdge = z.output<typeof edgeSchema>;

interface SharedObjects {
  nodes: SharedNode[];
  edges: SharedEdge[];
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

function readObjects(dataFile: string): SharedObjects {
  // The first line has the counters for new IDs, which follow from the objects.
  const [, ...lines] = readSpecFile(dataFile).trim().split('\n');
  const objects: SharedObjects = { nodes: [], edges: [] };

  for (const line of lines) {
    const object = z.union([nodeSchema, edgeSchema]).parse(JSON.parse(line));
    if ('node' in object) {
      objects.nodes.push(object);
    } else {
      objects.edges.push(object);
    }
  }

  return objects;
}

async function addNode(client: Client, node: SharedNode): Promise<void> {
  const { setLine, parameters } = describeProperties(node.properties);
  const text = `write\n  add object: ${node.type}${setLine}\nend`;
  const receipt = await client.write({ text, parameters });

  checkId(receipt.created[0].id, node.node);
}

async function addEdge(
  client: Client,
  edge: SharedEdge,
  typeOfNode: Map<string, string>,
): Promise<void> {
  const query = createEdgeQuery(edge, typeOfNode);
  let edgeId = await connectNodes(client, query);

  // The examples leave out some IDs, so we use them up with edges that we remove again.
  while (Number(edgeId) < Number(edge.edge)) {
    await removeEdge(client, edge.type, edgeId);
    edgeId = await connectNodes(client, query);
  }

  checkId(edgeId, edge.edge);
}

function createEdgeQuery(edge: SharedEdge, typeOfNode: Map<string, string>): MqlQuery {
  const { setLine, parameters } = describeProperties(edge.properties);
  const text = `
    write
      node source: ${typeOfNode.get(edge.from)} by _id = $source
      node target: ${typeOfNode.get(edge.to)} by _id = $target
      connect source through object: ${edge.type} to target ${setLine}
    end`;

  return { text, parameters: { ...parameters, source: edge.from, target: edge.to } };
}

async function connectNodes(client: Client, query: MqlQuery): Promise<string> {
  const receipt = await client.write(query);

  return receipt.created[0].id;
}

async function removeEdge(client: Client, type: string, id: string): Promise<void> {
  const text = `write\n  edge object: ${type} by _id = $id\n  remove edge object\nend`;

  await client.write({ text, parameters: { id } });
}

function describeProperties(properties: Parameters): { setLine: string; parameters: Parameters } {
  const parameters: Parameters = {};
  const assignments: string[] = [];

  for (const [name, value] of Object.entries(properties)) {
    const parameterName = `value${assignments.length}`;
    parameters[parameterName] = value;
    assignments.push(`object.\`${name}\` = $${parameterName}`);
  }

  const setLine = assignments.length > 0 ? `\n  set ${assignments.join(', ')}` : '';
  return { setLine, parameters };
}

function checkId(actualId: string, expectedId: string): void {
  if (actualId !== expectedId) {
    throw new Error(`the object ${expectedId} got the ID ${actualId}`);
  }
}
