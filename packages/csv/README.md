# @ferro-js/csv

Fast, low-memory CSV parser & serializer for Node.js powered by Rust (`csv`).

## Install

```bash
npm install @ferro-js/csv
```

## Usage

```js
import { parseCsv, parseCsvRecords, stringifyCsv } from '@ferro-js/csv';

const rows = parseCsv('name,age\nAlice,30\nBob,25\n');
const records = parseCsvRecords('name,age\nAlice,30\nBob,25\n');
const csv = stringifyCsv([['name', 'age'], ['Alice', '30']]);
```

## Behaviour changes in 0.3.0

- `parseCsvRecords` keeps the column order of the header.
- Duplicate header cells throw, unless `duplicateHeaders: 'rename'` (later ones become `name_2`, `name_3`, ...).
- `formulaSafe` prefixes the cell with a real `'`, so `-5` is written as `'-5` and `parseCsv` does not strip it again; enable it only for files that will be opened in a spreadsheet.
- New `parseCsvAsync` / `parseCsvRecordsAsync`.
