# @ferro-js/totp

[![npm](https://img.shields.io/npm/v/@ferro-js/totp)](https://www.npmjs.com/package/@ferro-js/totp) ![license](https://img.shields.io/npm/l/@ferro-js/totp) ![node](https://img.shields.io/node/v/@ferro-js/totp)

RFC 6238 TOTP generator, verifier & `otpauth://` URI builder for Node.js powered by Rust (`hmac` + `sha1`/`sha2` + constant-time `subtle`).

## Install

```bash
npm install @ferro-js/totp
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { generateSecret, generateTotp, verifyTotp, buildOtpAuthUrl } from '@ferro-js/totp';

const secret = generateSecret();                 // base32, 20 random bytes by default
const url = buildOtpAuthUrl({ secret, issuer: 'Acme', accountName: 'alice@example.com' });
// otpauth://totp/Acme:alice%40example.com?secret=...&issuer=Acme&algorithm=SHA1&digits=6&period=30
// -> render it with @ferro-js/qr so authenticator apps can scan it

const code = generateTotp(secret);               // '492039'
verifyTotp(secret, code);                        // true
```

Comparison is constant time. Secrets must decode to at least 16 bytes.

### Options

```js
generateTotp(secret, { algorithm: 'SHA256', digits: 8, step: 60 });
verifyTotp(secret, token, { skew: 1 });          // accept the previous and next time step (max 10)
```

`algorithm` is `SHA1` (default, what authenticator apps expect), `SHA256` or `SHA512`.

### Blocking replays

A code must only work once. `verifyTotpCounter` returns the absolute time-step counter the code matched (or `null`); store it per user and pass it back as `lastUsedCounter`, so the same or an older code is rejected:

```js
const counter = verifyTotpCounter(secret, token, { skew: 1, lastUsedCounter: user.lastTotpCounter });
if (counter === null) throw new Error('Invalid or already used code');
user.lastTotpCounter = counter;                  // persist it
```

`verifyTotpDelta` returns the offset in steps instead (useful to detect clock drift).

### Counter-based codes (HOTP)

```js
generateHotp(secret, 42);
verifyHotp(secret, token, 42, { window: 5 });    // matched counter, or null
```

Secrets are zeroed in native memory after use.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface TotpOptions {
  /** Hash algorithm: `"SHA1"` (default), `"SHA256"`, or `"SHA512"`. */
  algorithm?: string
  /** Number of digits: 6 (default) to 8. */
  digits?: number
  /** Allowed time-step skew on each side during verification (default: 1, maximum: 10). */
  skew?: number
  /** Time step duration in seconds (default: 30). */
  step?: number
  /** Optional Unix timestamp in seconds (defaults to current system time). */
  timestamp?: number
  /**
   * Replay guard for verification: counters (`floor(timestamp / step)`) less than or equal to
   * this value are rejected. Store the counter returned by `verifyTotpCounter` after each
   * successful login and pass it back here.
   */
  lastUsedCounter?: number
}
export interface HotpOptions {
  /** Hash algorithm: `"SHA1"` (default), `"SHA256"`, or `"SHA512"`. */
  algorithm?: string
  /** Number of digits: 6 (default) to 8. */
  digits?: number
  /**
   * Look-ahead window for `verifyHotp`: counters `counter..=counter + window` are tried
   * (default: 0, maximum: 100). Ignored by `generateHotp`.
   */
  window?: number
}
export interface OtpAuthOptions {
  secret: string
  issuer: string
  accountName: string
  algorithm?: string
  digits?: number
  step?: number
}
/** Generate a cryptographically random Base32-encoded secret (default: 20 bytes / 160-bit, range 16..=64). */
export declare function generateSecret(numBytes?: number | undefined | null): string
/** Generate an RFC 4226 HOTP code for a Base32 secret and counter. */
export declare function generateHotp(secretBase32: string, counter: number, options?: HotpOptions | undefined | null): string
/** Generate an RFC 6238 TOTP code for a Base32 secret. */
export declare function generateTotp(secretBase32: string, options?: TotpOptions | undefined | null): string
/**
 * Verify a TOTP code in constant time and return the matched time-step delta (e.g. `-1`, `0`, `+1`),
 * or `null` if invalid. Pass `lastUsedCounter` to reject replays; see `verifyTotpCounter`.
 */
export declare function verifyTotpDelta(secretBase32: string, token: string, options?: TotpOptions | undefined | null): number | null
/**
 * Verify a TOTP code in constant time and return the absolute time-step counter it matched, or
 * `null` if invalid. Persist the counter and pass it as `lastUsedCounter` on the next call so a
 * code can't be used twice within its validity window.
 */
export declare function verifyTotpCounter(secretBase32: string, token: string, options?: TotpOptions | undefined | null): number | null
/** Verify a user-supplied TOTP code in constant time against a Base32 secret. */
export declare function verifyTotp(secretBase32: string, token: string, options?: TotpOptions | undefined | null): boolean
/**
 * Verify an RFC 4226 HOTP code in constant time. Tries `counter..=counter + window` and returns
 * the matching counter (store `matched + 1` as the next expected counter), or `null` if invalid.
 */
export declare function verifyHotp(secretBase32: string, token: string, counter: number, options?: HotpOptions | undefined | null): number | null
/** Build an RFC-compliant `otpauth://totp/...` URI for QR enrollment in authenticator apps. */
export declare function buildOtpAuthUrl(options: OtpAuthOptions): string
```

## Behaviour changes in 0.3.0

- Secrets shorter than 16 bytes throw; `skew` is capped at 10.
- Verification reports the absolute counter, and `lastUsedCounter` rejects replays of an already used code.
- New `verifyTotpCounter` and `verifyHotp`.
- Secrets are zeroized after use.

## License

MIT
