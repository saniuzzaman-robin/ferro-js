# @ferro-js/xlsx-web

Fast in-browser Excel (`.xlsx`) reader & writer powered by Rust (`calamine` + `rust_xlsxwriter`) + WebAssembly (`xlsx` / `exceljs` alternative).

## Usage

```ts
import init, { readXlsx, writeXlsx } from '@ferro-js/xlsx-web';

await init();
const bytes = writeXlsx([
  { name: 'Alumni', rows: [['Name', 'Year'], ['Ada', 2015]], boldHeader: true, autoFit: true },
]);
const sheets = readXlsx(bytes);
```
