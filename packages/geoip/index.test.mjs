import assert from 'node:assert/strict';
import test from 'node:test';
import { GeoIpReader } from './index.js';

test('GeoIpReader rejects invalid MMDB buffers and missing files cleanly', () => {
  assert.throws(() => GeoIpReader.fromBuffer(Buffer.from('not an mmdb')), /Invalid MMDB buffer/);
  assert.throws(() => GeoIpReader.openFile('/nonexistent/file.mmdb'), /Failed to open MMDB file/);
});
