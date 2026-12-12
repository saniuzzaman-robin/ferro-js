import assert from 'node:assert/strict';
import test from 'node:test';
import { decodeQr, generateQrPng, generateQrSvg } from './index.js';

test('generateQrSvg creates valid SVG markup', () => {
  const svg = generateQrSvg('https://github.com/saniuzzaman-robin/ferro-js', { ecl: 'H' });
  assert.ok(svg.startsWith('<svg'));
  assert.ok(svg.includes('</svg>'));
});

test('generateQrPng and decodeQr round-trip payload accurately', () => {
  const payload = 'https://ferro-js.dev/hello?id=42';
  const png = generateQrPng(payload, { size: 256, ecl: 'M' });
  assert.ok(Buffer.isBuffer(png));
  assert.ok(png.length > 100);

  const decoded = decodeQr(png);
  assert.deepEqual(decoded, [payload]);
});

test('generateQrPng rejects invalid size and ECL', () => {
  assert.throws(() => generateQrPng('hi', { size: 0 }), /between 1 and 4096/);
  assert.throws(() => generateQrSvg('hi', { ecl: 'Z' }), /Invalid error correction level/);
});
