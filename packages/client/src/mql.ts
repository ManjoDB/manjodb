import type { Parameter, Parameters } from './values.ts';

/** A query, and the values that belong to it. */
export interface MqlQuery {
  text: string;
  parameters: Parameters;
}

/**
 * Writes a query with its values in place: mql`find s: Service where s.tier = ${tier}`.
 * A value is sent apart from the text, so it can never change what the query does.
 */
export function mql(texts: TemplateStringsArray, ...values: Parameter[]): MqlQuery {
  const parameters: Parameters = {};
  let text = readText(texts, 0);

  for (const [index, value] of values.entries()) {
    const name = `value${index + 1}`;
    parameters[name] = value;
    text += `$${name}${readText(texts, index + 1)}`;
  }

  return { text, parameters };
}

// MQL has backslashes of its own, so it gets the text as it was typed. Only a backtick needs help,
// because JavaScript does not allow it here without a backslash.
function readText(texts: TemplateStringsArray, index: number): string {
  return texts.raw[index].replaceAll('\\`', '`');
}
