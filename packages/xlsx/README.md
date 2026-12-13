# @ferro-js/xlsx

[![npm](https://img.shields.io/npm/v/@ferro-js/xlsx)](https://www.npmjs.com/package/@ferro-js/xlsx) ![license](https://img.shields.io/npm/l/@ferro-js/xlsx) ![node](https://img.shields.io/node/v/@ferro-js/xlsx)

Fast, low-memory Excel (`.xlsx`) reader & writer for Node.js powered by Rust (`calamine` + `rust_xlsxwriter`).

## Install

```bash
npm install @ferro-js/xlsx
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { readFileSync, writeFileSync } from 'node:fs';
import { getSheetNames, readXlsx, readXlsxSheet, writeXlsx } from '@ferro-js/xlsx';

const buf = writeXlsx(
  [
    { name: 'People', rows: [['Name', 'Age', 'Joined'], ['Alice', 30, new Date('2024-01-15T00:00:00Z')], ['Bob', 25, null]] },
    { name: 'Notes', rows: [['Hello'], ['World']] },
  ],
  { boldHeader: true, freezeHeader: true, autoFit: true },
);
writeFileSync('people.xlsx', buf);

getSheetNames(buf);                 // ['People', 'Notes']
readXlsxSheet(buf, 'People').rows;  // [['Name','Age','Joined'], ['Alice', 30, '2024-01-15T00:00:00'], ['Bob', 25, null]]
readXlsx(readFileSync('people.xlsx')); // every sheet: [{ name, rows }]
```

### Cell values

| JS value | Written as | Read back as |
| --- | --- | --- |
| `string` | text | `string` |
| `number`, `BigInt` | number | `number` |
| `boolean` | boolean | `boolean` |
| `Date` | a real Excel date cell | ISO-8601 `string` (or the raw serial with `rawDates: true`) |
| `null` / `undefined` | empty cell | `null` |

Date-like *strings* stay text. Cyclic values throw instead of crashing the process. Formula cells are read as their cached result, and error cells as their Excel text (`#DIV/0!`).

### Reading safely

- Rows and columns are padded from `A1`, so a table starting at `C3` keeps its position.
- `maxCells` (default 5,000,000, counted from A1) rejects workbooks that would expand into memory you did not plan for. Raise it deliberately for large files.
- `readXlsxAsync` and `writeXlsxAsync` run on the libuv thread pool.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface SheetData {
  name: string
  rows: Array<Array<any>>
}
export interface ReadXlsxOptions {
  /** Keep raw Excel numeric date serials instead of converting to ISO-8601 strings (default: false). */
  rawDates?: boolean
  /**
   * Maximum number of cells (rows x columns, counted from A1) to materialize across all
   * sheets read; larger workbooks are rejected (default: 5,000,000).
   */
  maxCells?: number
}
export interface WriteXlsxOptions {
  /** Bold the first row of each sheet (default: false). */
  boldHeader?: boolean
  /** Freeze the first row so headers stay visible while scrolling (default: false). */
  freezeHeader?: boolean
  /** Auto-fit column widths to cell content (default: false). */
  autoFit?: boolean
}
/** List all sheet names in an `.xlsx` buffer without parsing cell data. */
export declare function getSheetNames(buffer: Buffer): Array<string>
/** Read a single named sheet from an `.xlsx` buffer (avoids parsing unused sheets). */
export declare function readXlsxSheet(buffer: Buffer, sheetName: string, options?: ReadXlsxOptions | undefined | null): SheetData
/** Read all sheets from an `.xlsx` buffer using `calamine`. */
export declare function readXlsx(buffer: Buffer, options?: ReadXlsxOptions | undefined | null): Array<SheetData>
/**
 * Write sheets and rows into an `.xlsx` buffer using `rust_xlsxwriter`.
 * Validates Excel's row (1,048,576) and column (16,384) limits to prevent silent truncation.
 */
export declare function writeXlsx(sheets: Array<SheetData>, options?: WriteXlsxOptions | undefined | null): Buffer
/** Async twin of `readXlsx`: parses on the libuv thread pool so the event loop stays free. */
export declare function readXlsxAsync(buffer: Buffer, options?: ReadXlsxOptions | undefined | null): Promise<Array<SheetData>>
/** Async twin of `writeXlsx`: builds the workbook on the libuv thread pool. */
export declare function writeXlsxAsync(sheets: Array<SheetData>, options?: WriteXlsxOptions | undefined | null): Promise<Buffer>
```

## Behaviour changes in 0.3.0

- `Date` cells are written as real Excel date cells (they used to be ISO strings); date-like strings stay text.
- Rows and columns are padded so the sheet origin is A1, as in Excel.
- `readXlsx` refuses workbooks with more than `maxCells` cells (default 5,000,000, counted from A1 including padding).
- Cell errors use their Excel text (`#DIV/0!`).
- Cyclic cell values throw instead of crashing; BigInt becomes a number.
- New `readXlsxAsync` / `writeXlsxAsync`.

## License

MIT
