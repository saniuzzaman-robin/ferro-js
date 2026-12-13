# @ferro-js/json-validate

[![npm](https://img.shields.io/npm/v/@ferro-js/json-validate)](https://www.npmjs.com/package/@ferro-js/json-validate) ![license](https://img.shields.io/npm/l/@ferro-js/json-validate) ![node](https://img.shields.io/node/v/@ferro-js/json-validate)

Compiled JSON Schema validator for Node.js powered by Rust (`jsonschema` + `serde_json`).

## Install

```bash
npm install @ferro-js/json-validate
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

Compile a schema once, then validate many documents:

```js
import { CompiledSchema } from '@ferro-js/json-validate';

const schema = new CompiledSchema({
  type: 'object',
  required: ['id', 'email'],
  properties: {
    id: { type: 'integer', minimum: 1 },
    email: { type: 'string', format: 'email' },
  },
});

schema.isValid({ id: 1, email: 'a@b.co' });      // true
schema.validate({ id: 0 });
// { valid: false, errors: [
//   { path: '/id', message: '0 is less than the minimum of 1', keyword: 'minimum', schemaPath: '/properties/id/minimum' },
//   { path: '', message: '"email" is a required property', keyword: 'required', schemaPath: '/required' } ] }
```

### Skipping the JS object

When the data arrives as text (an HTTP body, a file), validate the string directly. It is parsed in Rust and never becomes a V8 object tree:

```js
schema.isValidJsonStr(body);     // boolean, stops at the first error
schema.validateJsonStr(body);    // full ValidationResult
```

### Options

```js
new CompiledSchema(schema, {
  validateFormats: true,   // enforce `format` (email, uri, date-time, ...); off by default
  maxErrors: 20,           // stop collecting after 20 errors (default 100)
  schemas: {               // extra schemas reachable through $ref, keyed by absolute URI
    'https://example.com/address.json': { type: 'object', required: ['street'] },
  },
});
```

The constructor throws if the schema itself is invalid. Cyclic objects, objects nested deeper than 128 levels and BigInt values passed to `validate`/`isValid` are handled without crashing the process (the first two throw with the offending `$.path`).

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface ValidationIssue {
  /** JSON Pointer to the failing value in the instance. */
  path: string
  message: string
  /** The schema keyword that failed (e.g. `"type"`, `"required"`). */
  keyword: string
  /** JSON Pointer to the failing keyword in the schema. */
  schemaPath: string
}
export interface ValidationResult {
  valid: boolean
  errors: Array<ValidationIssue>
}
export interface CompiledSchemaOptions {
  /**
   * Enforce `format` keywords such as `email`, `uri` and `date-time` (default: false, i.e.
   * formats are annotations only, as the specification's default for newer drafts).
   */
  validateFormats?: boolean
  /** Maximum number of errors collected by `validate*` (default: 100). */
  maxErrors?: number
  /** Additional schemas that `$ref` can point to, keyed by absolute URI. */
  schemas?: Record<string, any>
}
/** A compiled JSON Schema validator held in native Rust memory for fast repeated validation. */
export declare class CompiledSchema {
  constructor(schema: any, options?: CompiledSchemaOptions | undefined | null)
  /** Fast boolean check on a raw JSON string (short-circuits on first error, zero error formatting). */
  isValidJsonStr(jsonStr: string): boolean
  /** Fast boolean check on an already-parsed JS value (short-circuits on first error). */
  isValid(value: any): boolean
  /** Validate a raw JSON string in Rust without first allocating a JS object tree in V8. */
  validateJsonStr(jsonStr: string): ValidationResult
  /** Validate an already-parsed JS value against the compiled schema. */
  validate(value: any): ValidationResult
}
```

## Behaviour changes in 0.3.0

- Format keywords (`email`, `date-time`, ...) are only checked when `validateFormats: true`.
- Results stop after `maxErrors` errors (default 100); errors carry `keyword` and `schemaPath`.
- Cyclic objects, objects nested deeper than 128 levels and BigInt values are handled (the first two throw with a `$.path`) instead of crashing the process.
- New: register local schemas for `$ref`.

## License

MIT
