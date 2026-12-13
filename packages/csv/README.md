# @ferro-js/csv

[![npm](https://img.shields.io/npm/v/@ferro-js/csv)](https://www.npmjs.com/package/@ferro-js/csv) ![license](https://img.shields.io/npm/l/@ferro-js/csv) ![node](https://img.shields.io/node/v/@ferro-js/csv)

Fast, low-memory CSV parser & serializer for Node.js powered by Rust (`csv`).

## Install

```bash
npm install @ferro-js/csv
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { parseCsv, parseCsvRecords, stringifyCsv } from '@ferro-js/csv';

// Rows as arrays of strings (a leading UTF-8 BOM is stripped for you)
const rows = parseCsv('name,age\nAlice,30\nBob,25\n');
// [['name','age'], ['Alice','30'], ['Bob','25']]

// Rows as objects keyed by the header, in header order
const records = parseCsvRecords('name,age\nAlice,30\nBob,25\n');
// [{ name: 'Alice', age: '30' }, { name: 'Bob', age: '25' }]

const csv = stringifyCsv([['name', 'note'], ['Alice', 'says "hi", twice']]);
// 'name,note\nAlice,"says ""hi"", twice"\n'
```

Every cell is a string; convert numbers and dates yourself.

### Parse options

```js
parseCsv('a;b\n1;2', { delimiter: ';' });
parseCsv('# comment\na,b\n', { comment: '#' });
parseCsv(' a , b \n', { trim: true });            // [['a', 'b']]
parseCsv('a,b\n1\n', { flexible: true });         // ragged rows allowed; the default is to throw
parseCsvRecords('id,id\n1,2\n', { duplicateHeaders: 'rename' }); // [{ id: '1', id_2: '2' }]
```

Input may be a string or a `Buffer`. A quoted field that is never closed runs to the end of the input.

### Writing files for Excel

```js
import { writeFileSync } from 'node:fs';

writeFileSync(
  'export.csv',
  stringifyCsv(rows, { bom: true, lineEnding: 'crlf', formulaSafe: true }),
);
```

- `bom: true` makes Excel open non-ASCII text as UTF-8.
- `formulaSafe: true` prefixes cells that start with `=`, `+`, `-`, `@`, tab or carriage return with `'`, which stops spreadsheet formula injection. The apostrophe is real data (`-5` is written as `'-5`), so only enable it for files people will open in a spreadsheet.

### Large inputs

`parseCsvAsync` and `parseCsvRecordsAsync` run on the libuv thread pool and keep the event loop free:

```js
const rows = await parseCsvAsync(await readFile('big.csv'));
```

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface CsvParseOptions {
  /** Single ASCII delimiter byte (default: `,`). */
  delimiter?: string
  /** Single ASCII quote byte (default: double quote). */
  quote?: string
  /** Optional single ASCII comment prefix byte (e.g. `#`). */
  comment?: string
  /** Allow rows with different column counts (default: false). */
  flexible?: boolean
  /** Trim leading/trailing whitespace from fields (default: false). */
  trim?: boolean
  /**
   * What `parseCsvRecords` does when two header cells are equal: `"error"` (default) or
   * `"rename"` (later ones become `name_2`, `name_3`, ...).
   */
  duplicateHeaders?: string
}
export interface CsvStringifyOptions {
  /** Single ASCII delimiter byte (default: `,`). */
  delimiter?: string
  /** Single ASCII quote byte (default: double quote). */
  quote?: string
  /** Prepend a UTF-8 BOM so Excel opens non-ASCII text cleanly (default: false). */
  bom?: boolean
  /**
   * Neutralize spreadsheet formula injection: any cell starting with `=`, `+`, `-`, `@`, tab or
   * carriage return gets a literal leading `'` (default: false). The apostrophe is real data
   * in the output, so negative numbers such as `-5` also become `'-5`, and `parseCsv` does not
   * strip it again. Only enable it for files that will be opened in a spreadsheet.
   */
  formulaSafe?: boolean
  /** Line ending: `"lf"` (default) or `"crlf"`. */
  lineEnding?: string
}
/** Parse CSV text or Buffer (auto-stripping any leading UTF-8 BOM) into a 2D array of strings. */
export declare function parseCsv(input: string | Buffer, options?: CsvParseOptions | undefined | null): Array<Array<string>>
/** Parse CSV text using the first row as object keys (auto-stripping any leading UTF-8 BOM). */
export declare function parseCsvRecords(input: string | Buffer, options?: CsvParseOptions | undefined | null): Array<Record<string, string>>
/** Serialize a 2D array of strings into RFC 4180 CSV text. */
export declare function stringifyCsv(rows: Array<Array<string>>, options?: CsvStringifyOptions | undefined | null): string
/** Async twin of `parseCsv`: parses on the libuv thread pool. */
export declare function parseCsvAsync(input: string | Buffer, options?: CsvParseOptions | undefined | null): Promise<Array<Array<string>>>
/** Async twin of `parseCsvRecords`: parses on the libuv thread pool. */
export declare function parseCsvRecordsAsync(input: string | Buffer, options?: CsvParseOptions | undefined | null): Promise<Array<Record<string, string>>>
```

## Behaviour changes in 0.3.0

- `parseCsvRecords` keeps the column order of the header.
- Duplicate header cells throw, unless `duplicateHeaders: 'rename'` (later ones become `name_2`, `name_3`, ...).
- `formulaSafe` prefixes the cell with a real `'`, so `-5` is written as `'-5` and `parseCsv` does not strip it again; enable it only for files that will be opened in a spreadsheet.
- New `parseCsvAsync` / `parseCsvRecordsAsync`.

## License

MIT
