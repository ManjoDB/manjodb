import assert from 'node:assert/strict';
import { test } from 'node:test';
import { html } from './html.ts';

test('a value cannot become a tag', () => {
  const page = html`<p title="${'"><script>'}">${"<b>&'"}</p>`;

  assert.equal(page.text, '<p title="&quot;&gt;&lt;script&gt;">&lt;b&gt;&amp;&#39;</p>');
});

test('HTML inside of HTML stays as it is', () => {
  const items = ['a', 'b'].map((name) => html`<li>${name}</li>`);

  assert.equal(html`${items}`.text, '<li>a</li><li>b</li>');
});
