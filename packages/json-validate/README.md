# @ferro-js/json-validate

Compiled JSON Schema validator for Node.js powered by Rust (`jsonschema` + `serde_json`).

## Install

```bash
npm install @ferro-js/json-validate
```

## Usage

```js
import { CompiledSchema } from '@ferro-js/json-validate';

const schema = new CompiledSchema({
  type: 'object',
  properties: {
    name: { type: 'string', minLength: 1 },
    age: { type: 'integer', minimum: 0 },
  },
  required: ['name', 'age'],
});

// Validate raw JSON strings in Rust before V8 allocates JS objects:
const result = schema.validateJsonStr('{"name":"Alice","age":30}');
// => { valid: true, errors: [] }
```

## Behaviour changes in 0.3.0

- Format keywords (`email`, `date-time`, ...) are only checked when `validateFormats: true`.
- Results stop after `maxErrors` errors (default 100); errors carry `keyword` and `schemaPath`.
- Cyclic objects, objects nested deeper than 128 levels and BigInt values are handled (the first two throw with a `$.path`) instead of crashing the process.
- New: register local schemas for `$ref`.
