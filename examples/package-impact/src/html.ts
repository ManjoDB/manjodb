/** HTML that is safe to send, because every value in it was escaped. */
export class SafeHtml {
  readonly text: string;

  constructor(text: string) {
    this.text = text;
  }
}

type HtmlValue = string | number | SafeHtml | SafeHtml[];

const ESCAPES = [
  ['&', '&amp;'],
  ['<', '&lt;'],
  ['>', '&gt;'],
  ['"', '&quot;'],
  ["'", '&#39;'],
] as const;

/** Writes HTML with values in it: html`<h1>${title}</h1>`. A value can never become a tag. */
export function html(texts: TemplateStringsArray, ...values: HtmlValue[]): SafeHtml {
  let result = texts[0];
  for (const [index, value] of values.entries()) {
    result += makeSafe(value) + texts[index + 1];
  }

  return new SafeHtml(result);
}

function makeSafe(value: HtmlValue): string {
  if (value instanceof SafeHtml) {
    return value.text;
  }

  if (Array.isArray(value)) {
    return value.map((item) => item.text).join('');
  }

  let text = String(value);
  for (const [character, escaped] of ESCAPES) {
    text = text.replaceAll(character, escaped);
  }

  return text;
}
