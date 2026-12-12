import assert from 'node:assert/strict';
import test from 'node:test';
import { formatPhone, isValidPhone, parsePhone } from './index.js';

test('parsePhone, isValidPhone, and formatPhone handle international & local numbers', () => {
  assert.equal(isValidPhone('+8801711000000'), true);
  assert.equal(isValidPhone('01711-000000', 'BD'), true);
  assert.equal(isValidPhone('not-a-phone'), false);

  const parsed = parsePhone('01711-000000', 'BD');
  assert.equal(parsed.valid, true);
  assert.equal(parsed.countryCode, 880);
  assert.equal(parsed.e164, '+8801711000000');

  assert.equal(formatPhone('01711000000', 'e164', 'BD'), '+8801711000000');
  assert.equal(formatPhone('+1 415 555 2671', 'international'), '+1 415-555-2671');
});

test('formatPhone rejects invalid format cleanly', () => {
  assert.throws(() => formatPhone('+8801711000000', 'bogus'), /Invalid phone format/);
});
