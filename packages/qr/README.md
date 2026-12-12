# @ferro-js/qr

Fast QR code SVG/PNG generator and image decoder for Node.js powered by Rust (`fast_qr` + `rqrr`).

## Install

```bash
npm install @ferro-js/qr
```

## Usage

```js
import { generateQrSvg, generateQrPng, decodeQr } from '@ferro-js/qr';

const svg = generateQrSvg('https://github.com/saniuzzaman-robin/ferro-js');
const png = generateQrPng('https://github.com/saniuzzaman-robin/ferro-js', { size: 256 });
const decoded = decodeQr(png);
```
