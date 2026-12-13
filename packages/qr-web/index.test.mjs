import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  decodeQrImage,
  generateQrPng,
  generateQrSvg,
  initSync,
} from './pkg/ferro_js_qr_web.js';

initSync({ module: readFileSync(new URL('./pkg/ferro_js_qr_web_bg.wasm', import.meta.url)) });

test('generateQrSvg, generateQrPng, and decodeQrImage round-trip', () => {
  const svg = generateQrSvg('https://ferro.dev', 'M', 2);
  assert.match(svg, /^<svg/);

  const png = generateQrPng('https://ferro.dev', 256, 'M', 4);
  assert.ok(png instanceof Uint8Array && png.length > 100);
  const decoded = decodeQrImage(png);
  assert.deepEqual(decoded, ['https://ferro.dev']);
});
