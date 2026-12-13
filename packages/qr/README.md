# @ferro-js/qr

[![npm](https://img.shields.io/npm/v/@ferro-js/qr)](https://www.npmjs.com/package/@ferro-js/qr) ![license](https://img.shields.io/npm/l/@ferro-js/qr) ![node](https://img.shields.io/node/v/@ferro-js/qr)

Fast QR code SVG/PNG generator and image decoder for Node.js powered by Rust (`fast_qr` + `rqrr`).

## Install

```bash
npm install @ferro-js/qr
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

```js
import { writeFileSync, readFileSync } from 'node:fs';
import { generateQrSvg, generateQrPng, decodeQr } from '@ferro-js/qr';

const svg = generateQrSvg('https://example.com', { ecl: 'M', margin: 4, darkColor: '#000000', lightColor: '#ffffff' });
writeFileSync('qr.svg', svg);

const png = generateQrPng('https://example.com', { size: 512 });
writeFileSync('qr.png', png);

decodeQr(readFileSync('qr.png'));   // ['https://example.com']
```

### Options

| Option | Default | Notes |
| --- | --- | --- |
| `ecl` | `"M"` | Error correction level: `"L"`, `"M"`, `"Q"` or `"H"`. Higher levels survive more damage but need a denser code. |
| `size` | `256` | PNG width/height in pixels (max 4096); used by `generateQrPng` only. The SVG scales to any size. |
| `margin` | `4` | Quiet zone in modules; clamped to 64. |
| `darkColor` / `lightColor` | black / white | Hex colours; `lightColor: '#ffffff00'` gives a transparent background. Keep enough contrast for scanners. |

### Decoding

`decodeQr(buffer)` takes an image buffer (PNG, JPEG, ...) and returns the text of every code it finds (empty array when none). It throws when it detects a code but cannot decode it, and when the buffer is not a readable image. `decodeQrAsync` does the same on the libuv thread pool, which is worth using for large photos.

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface QrOptions {
  /** Error correction level: `"L"`, `"M"` (default), `"Q"`, or `"H"`. */
  ecl?: string
  /** Output PNG width/height in pixels (default: 256, max: 4096). Used by `generateQrPng`. */
  size?: number
  /** Quiet-zone margin in modules (default: 4, values above 64 are clamped to 64). */
  margin?: number
  /** Foreground module color as hex (e.g. `"#000000"`). */
  darkColor?: string
  /** Background color as hex (e.g. `"#ffffff"` or `"#ffffff00"` for transparent). */
  lightColor?: string
}
/** Generate a QR code as an SVG string. */
export declare function generateQrSvg(content: string, options?: QrOptions | undefined | null): string
/** Generate a QR code as a PNG buffer. */
export declare function generateQrPng(content: string, options?: QrOptions | undefined | null): Buffer
/**
 * Decode all QR codes found inside a PNG, JPEG, or WebP image buffer (codes that are detected
 * but unreadable are skipped when others decode; if none decode, an error is thrown),
 * with strict dimension & memory limits to guard against decompression bombs.
 */
export declare function decodeQr(buffer: Buffer): Array<string>
/** Async twin of `decodeQr`: decodes the image on the libuv thread pool. */
export declare function decodeQrAsync(buffer: Buffer): Promise<Array<string>>
```

## Behaviour changes in 0.3.0

- `margin` is clamped to 64.
- `decodeQr` throws when a code is detected but cannot be decoded, instead of returning nothing.
- New `decodeQrAsync`.

## License

MIT
