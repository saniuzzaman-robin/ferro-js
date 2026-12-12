import assert from 'node:assert/strict';
import test from 'node:test';
import { decodeQr, generateQrPng, generateQrSvg } from './index.js';

test('generateQrSvg supports custom colors and ecl', () => {
  const svg = generateQrSvg('https://github.com/saniuzzaman-robin/ferro-js', {
    ecl: 'H',
    darkColor: '#111827',
    lightColor: '#ffffff00',
  });
  assert.ok(svg.startsWith('<svg'));
  assert.ok(svg.includes('#111827'));
});

test('generateQrPng and decodeQr round-trip payload accurately', () => {
  const payload = 'https://ferro-js.dev/hello?id=42';
  const png = generateQrPng(payload, { size: 256, ecl: 'M' });
  assert.deepEqual(decodeQr(png), [payload]);
});

test('generateQrPng rejects invalid size, color, and ECL', () => {
  assert.throws(() => generateQrPng('hi', { size: 0 }), /between 1 and 4096/);
  assert.throws(() => generateQrSvg('hi', { darkColor: 'red' }), /Invalid darkColor/);
  assert.throws(() => generateQrSvg('hi', { ecl: 'Z' }), /Invalid error correction level/);
});
