import { readFile } from 'node:fs/promises';
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { SafeHtml } from './html.ts';
import type { PackageList } from './package-list.ts';
import type { PackageStore } from './package-store.ts';
import * as pages from './pages.ts';

const STYLE_FILE = new URL('./style.css', import.meta.url);
const ALLOWED_HOST = /^(localhost|127\.0\.0\.1):\d+$/;

const SECURITY_HEADERS = {
  'content-security-policy':
    "default-src 'none'; style-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
  'referrer-policy': 'same-origin',
  'x-content-type-options': 'nosniff',
};

interface Answer {
  status: number;
  type: 'text/html' | 'text/css';
  text: string;
}

export interface WebServerOptions {
  store: PackageStore;
  /** Reads the newest lists, for the button on the first page. */
  readPackages: () => Promise<PackageList>;
}

/** Shows the packages as web pages. Every page is finished HTML, so the browser runs no code. */
export class WebServer {
  private readonly store: PackageStore;
  private readonly readPackages: () => Promise<PackageList>;

  constructor(options: WebServerOptions) {
    this.store = options.store;
    this.readPackages = options.readPackages;
  }

  /** Starts to listen, for this computer only. */
  async listen(port: number): Promise<Server> {
    const server = createServer((request, response) => this.respond(request, response));
    await new Promise<void>((resolve, reject) => {
      server.on('error', reject);
      server.listen(port, '127.0.0.1', resolve);
    });

    return server;
  }

  private async respond(request: IncomingMessage, response: ServerResponse): Promise<void> {
    const answer = await this.createAnswerOrError(request);

    response.writeHead(answer.status, {
      ...SECURITY_HEADERS,
      'content-type': `${answer.type}; charset=utf-8`,
    });
    response.end(answer.text);
  }

  private async createAnswerOrError(request: IncomingMessage): Promise<Answer> {
    try {
      return await this.createAnswer(request);
    } catch (error) {
      console.error(error);
      return showError(500, 'That did not work', 'Is the ManjoDB server still running?');
    }
  }

  private async createAnswer(request: IncomingMessage): Promise<Answer> {
    // Another website could point its own name to this computer.
    if (!ALLOWED_HOST.test(request.headers.host ?? '')) {
      return showError(403, 'Not allowed', 'Open this application as localhost.');
    }

    const url = new URL(request.url ?? '/', 'http://localhost');
    switch (`${request.method} ${url.pathname}`) {
      case 'GET /':
        return show(pages.createHomePage(await this.store.countPackages()));
      case 'GET /search':
        return this.search(url);
      case 'GET /package':
        return this.showImpact(url);
      case 'POST /import':
        return this.importPackages(request);
      case 'GET /style.css':
        return { status: 200, type: 'text/css', text: await readFile(STYLE_FILE, 'utf8') };
      default:
        return showError(404, 'No such page', 'Search for a package, or go back to the start.');
    }
  }

  private async search(url: URL): Promise<Answer> {
    const text = url.searchParams.get('text')?.trim();
    if (!text) {
      return showError(400, 'Nothing to search for', 'Type a part of the name of a package.');
    }

    return show(pages.createSearchPage(text, await this.store.findPackages(text)));
  }

  private async showImpact(url: URL): Promise<Answer> {
    const key = url.searchParams.get('key') ?? '';
    const impact = await this.store.findImpact(key);
    if (!impact) {
      return showError(404, 'No such package', 'It may be gone since the lists were read again.');
    }

    return show(pages.createImpactPage(impact));
  }

  private async importPackages(request: IncomingMessage): Promise<Answer> {
    // The browser says where a form was. Another website must not start an import.
    if (request.headers['sec-fetch-site'] !== 'same-origin') {
      return showError(403, 'Not allowed', 'Use the button on the first page.');
    }

    const summary = await this.store.importPackages(await this.readPackages());
    return show(pages.createImportPage(summary));
  }
}

function show(page: SafeHtml): Answer {
  return { status: 200, type: 'text/html', text: page.text };
}

function showError(status: number, title: string, explanation: string): Answer {
  return { status, type: 'text/html', text: pages.createErrorPage(title, explanation).text };
}
