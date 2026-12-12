import assert from 'node:assert/strict';
import test from 'node:test';
import { buildOtpAuthUrl, generateSecret, generateTotp, verifyTotp } from './index.js';

test('generateSecret, generateTotp, verifyTotp, and buildOtpAuthUrl round-trip', () => {
  const secret = generateSecret();
  assert.ok(secret.length >= 26);

  const ts = 1_700_000_000;
  const code = generateTotp(secret, { timestamp: ts });
  assert.equal(code.length, 6);
  assert.equal(verifyTotp(secret, code, { timestamp: ts }), true);
  assert.equal(verifyTotp(secret, code, { timestamp: ts + 30, skew: 1 }), true);
  assert.equal(verifyTotp(secret, code, { timestamp: ts + 300, skew: 1 }), false);

  const url = buildOtpAuthUrl({
    secret,
    issuer: 'FerroJS',
    accountName: 'alice@example.com',
  });
  assert.ok(url.startsWith('otpauth://totp/'));
  assert.ok(url.includes('issuer=FerroJS'));
});

test('generateTotp rejects invalid Base32 secret cleanly', () => {
  assert.throws(() => generateTotp('!!!not-base32!!!'), /Invalid Base32/);
});
