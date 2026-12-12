import assert from 'node:assert/strict';
import test from 'node:test';
import {
  buildOtpAuthUrl,
  generateHotp,
  generateSecret,
  generateTotp,
  verifyTotp,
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
