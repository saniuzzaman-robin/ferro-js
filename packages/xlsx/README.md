# @ferro-js/xlsx

Fast, low-memory Excel (`.xlsx`) reader & writer for Node.js powered by Rust (`calamine` + `rust_xlsxwriter`).

## Install

```bash
npm install @ferro-js/xlsx
```

## Usage

```js
import { readXlsx, writeXlsx } from '@ferro-js/xlsx';

const buffer = writeXlsx([
  {
    name: 'Users',
    rows: [
      ['Name', 'Age', 'Active'],
      ['Alice', 30, true],
    ],
  },
]);

const sheets = readXlsx(buffer);
console.log(sheets[0].rows);
```

## Behaviour changes in 0.3.0

- `Date` cells are written as real Excel date cells (they used to be ISO strings); date-like strings stay text.
- Rows and columns are padded so the sheet origin is A1, as in Excel.
- `readXlsx` refuses workbooks with more than `maxCells` cells (default 5,000,000, counted from A1 including padding).
- Cell errors use their Excel text (`#DIV/0!`).
- Cyclic cell values throw instead of crashing; BigInt becomes a number.
- New `readXlsxAsync` / `writeXlsxAsync`.
