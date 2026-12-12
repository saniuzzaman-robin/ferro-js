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
