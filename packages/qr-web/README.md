# @ferro-js/qr-web

Fast QR code SVG/PNG generator & image decoder for browsers powered by Rust + WebAssembly (`qrcode` + `jsqr` alternative).

## Usage

```ts
import init, { generateQrSvg, generateQrPng, decodeQrImage } from '@ferro-js/qr-web';

await init();
const svg = generateQrSvg('https://example.com', 'M', 2);
const png = generateQrPng('https://example.com', 256);
const decoded = decodeQrImage(png);
```
