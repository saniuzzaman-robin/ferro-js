import assert from 'node:assert/strict';
import test from 'node:test';
import { CompiledSchema } from './index.js';

test('CompiledSchema validates JSON strings and objects', () => {
  const schema = new CompiledSchema({
    type: 'object',
    properties: {
      name: { type: 'string', minLength: 1 },
      age: { type: 'integer', minimum: 0 },
    },
    required: ['name', 'age'],
    additionalProperties: false,
  });

  const ok = schema.validateJsonStr('{"name":"Alice","age":30}');
  assert.equal(ok.valid, true);
  assert.deepEqual(ok.errors, []);

  const bad = schema.validate({ name: '', age: -5 });
  assert.equal(bad.valid, false);
  assert.equal(bad.errors.length, 2);
});
