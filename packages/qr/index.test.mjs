import assert from 'node:assert/strict';
import test from 'node:test';
import { decodeQr, decodeQrAsync, generateQrPng, generateQrSvg } from './index.js';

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

test('margin above 64 is clamped instead of producing a huge image', () => {
  assert.equal(generateQrSvg('x', { margin: 1_000_000 }), generateQrSvg('x', { margin: 64 }));
});

test('decodeQrAsync matches decodeQr and rejects non-images', async () => {
  const png = generateQrPng('https://example.com/async', { size: 300 });
  assert.deepEqual(await decodeQrAsync(png), ['https://example.com/async']);
  await assert.rejects(decodeQrAsync(Buffer.from('not an image')), /Failed to (identify|decode)/);
});

test('decodeQr returns [] for an image without codes', () => {
  const blank = generateQrPng('x', { size: 64, darkColor: '#ffffff', lightColor: '#ffffff' });
  assert.deepEqual(decodeQr(blank), []);
});
