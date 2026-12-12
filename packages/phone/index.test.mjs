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

test('nationalNumber keeps significant leading zeros and type is reported', () => {
  const it = parsePhone('+390612345678');
  assert.equal(it.nationalNumber, '0612345678');
  assert.equal(parsePhone('+8801712345678').type, 'mobile');
  assert.equal(parsePhone('+442071838750').type, 'fixed_line');
  assert.equal(parsePhone('+14155552671').type, 'fixed_line_or_mobile');
});

test('isValidPhone returns false for unparseable input and throws only for a bad country argument', () => {
  assert.equal(isValidPhone('not a number', 'BD'), false);
  assert.equal(isValidPhone('', undefined), false);
  assert.throws(() => isValidPhone('01712345678', 'XX'), /Invalid ISO-3166/);
});
