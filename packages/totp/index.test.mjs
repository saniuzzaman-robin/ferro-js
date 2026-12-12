import assert from 'node:assert/strict';
import test from 'node:test';
import {
  buildOtpAuthUrl,
  generateHotp,
  generateSecret,
  generateTotp,
  verifyHotp,
  verifyTotp,
  verifyTotpCounter,
  verifyTotpDelta,
} from './index.js';

// RFC 4226 / RFC 6238 official test vector: ASCII "12345678901234567890" -> Base32 "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
const RFC_SECRET_B32 = 'GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ';

test('RFC 4226 HOTP & RFC 6238 TOTP official test vectors match exactly', () => {
  assert.equal(generateHotp(RFC_SECRET_B32, 0), '755224');
  assert.equal(generateHotp(RFC_SECRET_B32, 1), '287082');
  assert.equal(generateHotp(RFC_SECRET_B32, 2), '359152');

  // RFC 6238 Table 1 (SHA1, 8 digits, t=59 -> 94287082)
  assert.equal(generateTotp(RFC_SECRET_B32, { timestamp: 59, digits: 8, algorithm: 'SHA1' }), '94287082');
});

test('generateSecret, verifyTotpDelta, and buildOtpAuthUrl work end-to-end', () => {
  const secret = generateSecret(20);
  assert.equal(secret.length, 32);

  const ts = 1_700_000_000;
  const code = generateTotp(secret, { timestamp: ts });
  assert.equal(verifyTotp(secret, code, { timestamp: ts }), true);
  assert.equal(verifyTotpDelta(secret, code, { timestamp: ts }), 0);
  assert.equal(verifyTotpDelta(secret, code, { timestamp: ts + 30, skew: 1 }), -1);
  assert.equal(verifyTotpDelta(secret, code, { timestamp: ts + 300, skew: 1 }), null);

  const url = buildOtpAuthUrl({
    secret,
    issuer: 'Ferro JS',
    accountName: 'alice@example.com',
  });
  assert.ok(url.startsWith('otpauth://totp/Ferro%20JS:alice%40example.com?'));
  assert.ok(url.includes(`secret=${secret}`));
});

test('generateTotp rejects invalid Base32 secret cleanly', () => {
  assert.throws(() => generateTotp('!!!not-base32!!!'), /Invalid Base32/);
});

test('verifyTotpCounter returns the absolute counter and lastUsedCounter blocks replays', () => {
  const ts = 1_700_000_010;
  const counter = Math.floor(ts / 30);
  const code = generateTotp(RFC_SECRET_B32, { timestamp: ts });
  assert.equal(verifyTotpCounter(RFC_SECRET_B32, code, { timestamp: ts }), counter);
  // Same code again after the counter was stored: rejected, even though it's still in the window.
  assert.equal(verifyTotpCounter(RFC_SECRET_B32, code, { timestamp: ts, lastUsedCounter: counter }), null);
  assert.equal(verifyTotp(RFC_SECRET_B32, code, { timestamp: ts + 30, lastUsedCounter: counter }), false);
  assert.equal(verifyTotp(RFC_SECRET_B32, code, { timestamp: ts, lastUsedCounter: counter - 1 }), true);
});

test('secrets shorter than 16 bytes and skew above 10 are rejected', () => {
  const short = 'GEZDGNBVGY3TQOJQ'; // 10 bytes
  assert.throws(() => generateTotp(short), /too short/);
  assert.throws(() => verifyTotp(short, '123456'), /too short/);
  assert.throws(() => buildOtpAuthUrl({ secret: short, issuer: 'x', accountName: 'y' }), /too short/);
  assert.throws(() => verifyTotp(RFC_SECRET_B32, '123456', { skew: 11 }), /skew must be <= 10/);
  assert.equal(verifyTotp(RFC_SECRET_B32, '000000', { skew: 10, timestamp: 59 }), false);
});

test('verifyHotp matches the RFC 4226 vectors and honours the look-ahead window', () => {
  assert.equal(verifyHotp(RFC_SECRET_B32, '755224', 0), 0);
  assert.equal(verifyHotp(RFC_SECRET_B32, '287082', 0), null);
  assert.equal(verifyHotp(RFC_SECRET_B32, '287082', 0, { window: 1 }), 1);
  assert.equal(verifyHotp(RFC_SECRET_B32, '359152', 0, { window: 5 }), 2);
  assert.throws(() => verifyHotp(RFC_SECRET_B32, '755224', 0, { window: 101 }), /window/);
  assert.throws(() => verifyHotp(RFC_SECRET_B32, '755224', -1), /counter/);
});
