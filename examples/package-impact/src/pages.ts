import { html, type SafeHtml } from './html.ts';
import type { Package } from './package-list.ts';
import type { AffectedPackage, Impact, ImportSummary } from './package-store.ts';

const NOTHING = html``;

interface Page {
  title: string;
  searchText: string;
  content: SafeHtml;
}

/** The first page, which explains what the application is for. */
export function createHomePage(packageCount: number): SafeHtml {
  return createPage({
    title: 'Which package worries you?',
    searchText: '',
    content: html`
      <p class="lead">
        This project uses ${packageCount} packages. Search for one to see everything that can break
        if it has a problem, and why.
      </p>
      <p>
        Try <a href="/search?text=zod">zod</a>, <a href="/search?text=serde">serde</a>, or
        <a href="/search?text=semver">semver</a>.
      </p>
      <form action="/import" method="post">
        <button type="submit" class="quiet">Read the package lists again</button>
      </form>
    `,
  });
}

/** The packages whose name fits the search. */
export function createSearchPage(searchText: string, packages: Package[]): SafeHtml {
  const results =
    packages.length === 0
      ? html`<p>No package has this name. Try a shorter part of it.</p>`
      : html`<ul class="packages">
          ${packages.map(createSearchResult)}
        </ul>`;

  return createPage({
    title: `Packages named “${searchText}”`,
    searchText,
    content: results,
  });
}

/** Everything that can break if one package has a problem. */
export function createImpactPage(impact: Impact): SafeHtml {
  const { name, version } = impact.package;
  const ours = impact.affected.filter((item) => item.package.registry === 'ours');
  const others = impact.affected.filter((item) => item.package.registry !== 'ours');

  return createPage({
    title: `${name} ${version}`,
    searchText: name,
    content: html`
      <p class="lead">${describeImpact(impact.affected.length, ours.length)}</p>
      ${impact.isComplete ? NOTHING : html`<p>There are more than this page shows.</p>`}
      ${createSection('Packages of this project', ours)}
      ${createSection('Other packages in between', others)}
    `,
  });
}

/** What has changed since the lists were read the last time. */
export function createImportPage(summary: ImportSummary): SafeHtml {
  return createPage({
    title: 'The lists are up to date',
    searchText: '',
    content: html`
      <dl>
        <div>
          <dt>New packages</dt>
          <dd>${summary.addedPackages}</dd>
        </div>
        <div>
          <dt>Removed packages</dt>
          <dd>${summary.removedPackages}</dd>
        </div>
        <div>
          <dt>New dependencies</dt>
          <dd>${summary.addedDependencies}</dd>
        </div>
        <div>
          <dt>Removed dependencies</dt>
          <dd>${summary.removedDependencies}</dd>
        </div>
      </dl>
    `,
  });
}

/** A page for something that went wrong. */
export function createErrorPage(title: string, explanation: string): SafeHtml {
  return createPage({ title, searchText: '', content: html`<p>${explanation}</p>` });
}

function createPage({ title, searchText, content }: Page): SafeHtml {
  return html`<!doctype html>
    <html lang="en">
      <head>
        <meta charset="utf-8" />
        <meta name="viewport" content="width=device-width, initial-scale=1" />
        <meta name="color-scheme" content="light dark" />
        <title>${title} · What breaks?</title>
        <link rel="stylesheet" href="/style.css" />
      </head>
      <body>
        <header>
          <a class="home" href="/">What breaks?</a>
          <search>
            <form action="/search" method="get">
              <label for="text">Package name</label>
              <div class="field">
                <input
                  type="search"
                  id="text"
                  name="text"
                  value="${searchText}"
                  required
                  maxlength="200"
                  autocapitalize="none"
                  autocorrect="off"
                  spellcheck="false"
                />
                <button type="submit">Search</button>
              </div>
            </form>
          </search>
        </header>
        <main>
          <h1>${title}</h1>
          ${content}
        </main>
      </body>
    </html>`;
}

function createSearchResult(item: Package): SafeHtml {
  return html`<li>${createPackageLink(item)} <span class="registry">${item.registry}</span></li>`;
}

function createPackageLink(item: Package): SafeHtml {
  const address = `/package?key=${encodeURIComponent(item.key)}`;

  return html`<a href="${address}">${item.name}${createVersion(item)}</a>`;
}

// Our own packages have no versions.
function createVersion(item: Package): SafeHtml {
  return item.registry === 'ours' ? NOTHING : html` <span class="version">${item.version}</span>`;
}

function describeImpact(affectedCount: number, oursCount: number): string {
  if (affectedCount === 0) {
    return 'No other package uses this one, so nothing else can break.';
  }

  const affected = affectedCount === 1 ? '1 other package' : `${affectedCount} other packages`;
  return `If it has a problem, ${affected} can break, and ${oursCount} of them belong to this project.`;
}

function createSection(title: string, items: AffectedPackage[]): SafeHtml {
  if (items.length === 0) {
    return NOTHING;
  }

  return html`
    <section>
      <h2>${title} <span class="count">${items.length}</span></h2>
      <ul class="affected">
        ${items.map(createAffectedPackage)}
      </ul>
    </section>
  `;
}

function createAffectedPackage(item: AffectedPackage): SafeHtml {
  return html`<li>
    <span class="affected-name">${createPackageLink(item.package)}</span>
    <span class="reason">${describeReason(item.chain)}</span>
  </li>`;
}

// The chain starts at the package with the problem and ends at the affected one.
function describeReason(chain: Package[]): SafeHtml {
  const inBetween = chain.slice(1, -1).toReversed();
  if (inBetween.length === 0) {
    return html`uses it directly`;
  }

  const links = inBetween.map((item) => html`<li>${createPackageLink(item)}</li>`);
  return html`through
    <ol class="chain">
      ${links}
    </ol>`;
}
