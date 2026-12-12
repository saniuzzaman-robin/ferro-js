import assert from 'node:assert/strict';
import test from 'node:test';
import { formatPhone, isValidPhone, parsePhone } from './index.js';

test('parsePhone returns detected country ISO code alongside formatted numbers', () => {
  assert.equal(isValidPhone('+8801711000000'), true);
  assert.equal(isValidPhone('not-a-phone'), false);

  const parsed = parsePhone('01711-000000', 'BD');
  assert.equal(parsed.valid, true);
  assert.equal(parsed.country, 'BD');
  assert.equal(parsed.countryCode, 880);
  assert.equal(parsed.e164, '+8801711000000');

  assert.equal(formatPhone('01711000000', 'e164', 'BD'), '+8801711000000');
});
