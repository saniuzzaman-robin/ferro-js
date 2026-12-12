# @ferro-js/totp

RFC 6238 TOTP generator, verifier & `otpauth://` URI builder for Node.js powered by Rust (`hmac` + `sha1`/`sha2` + constant-time `subtle`).

## Install

```bash
npm install @ferro-js/totp
```

## Usage

```js
import { generateSecret, generateTotp, verifyTotp, buildOtpAuthUrl } from '@ferro-js/totp';

const secret = generateSecret();
const code = generateTotp(secret);
verifyTotp(secret, code); // => true
const uri = buildOtpAuthUrl({ secret, issuer: 'MyApp', accountName: 'alice@example.com' });
```
