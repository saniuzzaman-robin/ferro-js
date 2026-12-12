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
