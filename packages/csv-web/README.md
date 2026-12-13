# @ferro-js/csv-web

High-speed RFC 4180 CSV parser & stringifier for browsers powered by Rust + WebAssembly (`papaparse` alternative).

## Usage

```ts
import init, { parseCsv, stringifyCsv } from '@ferro-js/csv-web';

await init();
const rows = parseCsv('name,age\nAlice,30\nBob,25');
const csv = stringifyCsv([['Alice', '30']], { headers: ['name', 'age'], bom: true });
```
