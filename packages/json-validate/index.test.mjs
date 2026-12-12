import assert from 'node:assert/strict';
import test from 'node:test';
import { CompiledSchema } from './index.js';

test('CompiledSchema supports fast isValid and detailed validate', () => {
  const schema = new CompiledSchema({
    type: 'object',
    properties: {
      name: { type: 'string', minLength: 1 },
      age: { type: 'integer', minimum: 0 },
    },
    required: ['name', 'age'],
    additionalProperties: false,
  });

  assert.equal(schema.isValidJsonStr('{"name":"Alice","age":30}'), true);
  assert.equal(schema.isValid({ name: 'Alice', age: 30 }), true);
  assert.equal(schema.isValid({ name: '', age: -5 }), false);

  const ok = schema.validateJsonStr('{"name":"Alice","age":30}');
  assert.equal(ok.valid, true);
  assert.deepEqual(ok.errors, []);

  const bad = schema.validate({ name: '', age: -5 });
  assert.equal(bad.valid, false);
  assert.equal(bad.errors.length, 2);
});

test('cyclic and over-deep values throw instead of crashing the process', () => {
  const schema = new CompiledSchema({});
  const cyclic = {};
  cyclic.self = cyclic;
  assert.throws(() => schema.isValid(cyclic), /Cyclic reference cannot be converted to JSON at \$\.self/);
  assert.throws(() => schema.validate([cyclic]), /Cyclic reference/);

  let deep = {};
  for (let i = 0; i < 200; i++) deep = { deep };
  assert.throws(() => schema.isValid(deep), /nested deeper than 128 levels/);

  // Shared (non-cyclic) references are fine.
  const shared = { k: 1 };
  assert.equal(schema.isValid({ a: shared, b: [shared, shared] }), true);
});

test('BigInt, Date, large integers and undefined convert like JSON', () => {
  assert.equal(new CompiledSchema({ type: 'integer' }).isValid(10n ** 15n), true);
  // Beyond i64 a BigInt keeps every digit as a string.
  assert.equal(new CompiledSchema({ const: '1000000000000000000000000000000' }).isValid(10n ** 30n), true);
  assert.equal(new CompiledSchema({ const: '1970-01-01T00:00:00.000Z' }).isValid(new Date(0)), true);
  assert.equal(new CompiledSchema({ type: 'integer', minimum: 5000000001 }).isValid(5000000001), true);
  const required = new CompiledSchema({ type: 'object', required: ['x'] });
  assert.equal(required.isValid({ x: undefined }), false);
  assert.equal(new CompiledSchema({ type: 'array', items: { type: 'null' } }).isValid([undefined, () => 1]), true);
});
