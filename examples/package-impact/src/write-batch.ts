import type { Client, Parameters } from '@manjodb/client';

// One query can have at most 256 parameters, and one package or dependency adds up to 4.
const FULL_AT = 250;

/** Sends many small changes in a few large writes, because one write for each would be slow. */
export class WriteBatch {
  private readonly client: Client;
  private lines: string[] = [];
  private parameters: Parameters = {};
  private valueCount = 0;

  constructor(client: Client) {
    this.client = client;
  }

  addLine(line: string): void {
    this.lines.push(line);
  }

  /** Returns the name under which a line can use the value. */
  addValue(value: string): string {
    this.valueCount++;
    const name = `value${this.valueCount}`;
    this.parameters[name] = value;

    return `$${name}`;
  }

  async sendIfFull(): Promise<void> {
    if (this.valueCount >= FULL_AT) {
      await this.send();
    }
  }

  async send(): Promise<void> {
    if (this.lines.length === 0) {
      return;
    }

    const text = ['write', ...this.lines, 'end'].join('\n');
    await this.client.write({ text, parameters: this.parameters });

    this.lines = [];
    this.parameters = {};
    this.valueCount = 0;
  }
}
