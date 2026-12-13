# @ferro-js/phone

[![npm](https://img.shields.io/npm/v/@ferro-js/phone)](https://www.npmjs.com/package/@ferro-js/phone) ![license](https://img.shields.io/npm/l/@ferro-js/phone) ![node](https://img.shields.io/node/v/@ferro-js/phone)

Fast international phone number parser, validator & formatter for Node.js powered by Rust (`phonenumber`).

## Install

```bash
npm install @ferro-js/phone
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { parsePhone, isValidPhone, formatPhone } from '@ferro-js/phone';

parsePhone('+1 650 253 0000');
// { valid: true, country: 'US', countryCode: 1, nationalNumber: '6502530000',
//   type: 'fixed_line_or_mobile', e164: '+16502530000', international: '+1 650-253-0000',
//   national: '(650) 253-0000', rfc3966: 'tel:+1-650-253-0000' }

parsePhone('020 7946 0958', 'GB').international;   // '+44 20 7946 0958'

isValidPhone('not a number');                      // false (never throws for unparseable input)
formatPhone('+16502530000', 'e164');               // '+16502530000'
```

Pass a default region (ISO 3166-1 alpha-2) as the last argument for numbers written without a `+`. An invalid region code is a caller bug and throws.

### Formats

`formatPhone(input, format, defaultCountry?)` accepts `"e164"`, `"international"`, `"national"` and `"rfc3966"` (case-insensitive). `parsePhone` returns all four renderings at once.

### Notes

- `nationalNumber` keeps leading zeros (Italian numbers, for instance).
- `type` is `mobile`, `fixed_line`, `fixed_line_or_mobile`, `toll_free`, `premium_rate`, `voip`, ... or `unknown`. It is `unknown` when the underlying library cannot place the number in a region.
- Validation is syntactic and range based; it cannot tell whether a number is actually in service.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface ParsedPhone {
  valid: boolean
  /** Detected ISO-3166 alpha-2 country code (e.g. `"BD"`, `"US"`), if resolvable. */
  country?: string
  countryCode: number
  /** National significant number, including any leading zeros that are part of it (e.g. Italy). */
  nationalNumber: string
  /**
   * Line type: `"mobile"`, `"fixed_line"`, `"fixed_line_or_mobile"`, `"toll_free"`,
   * `"premium_rate"`, `"voip"`, ... or `"unknown"`. Numbers whose region the underlying
   * library cannot resolve (e.g. Italian fixed lines with a leading `0`) report `"unknown"`.
   */
  type: string
  e164: string
  international: string
  national: string
  rfc3966: string
}
/** Parse a phone number and return its validity, detected country, and formatted representations. */
export declare function parsePhone(input: string, defaultCountry?: string | undefined | null): ParsedPhone
/** Check whether a string is a valid phone number (returns `false` instead of throwing on unparseable input). */
export declare function isValidPhone(input: string, defaultCountry?: string | undefined | null): boolean
/** Format a phone number as `"e164"`, `"international"`, `"national"`, or `"rfc3966"`. */
export declare function formatPhone(input: string, format: string, defaultCountry?: string | undefined | null): string
```

## Behaviour changes in 0.3.0

- `nationalNumber` keeps leading zeros.
- `isValidPhone` returns `false` for unparseable numbers instead of throwing (an invalid `defaultCountry` still throws, because that is a caller bug).
- New `type` field (`mobile`, `fixed_line`, ...); it is `"unknown"` for numbers the underlying library cannot place in a region.

## License

MIT
