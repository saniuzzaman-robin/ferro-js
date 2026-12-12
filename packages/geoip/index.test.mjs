import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { GeoIpReader } from './index.js';

test('GeoIpReader rejects invalid MMDB buffers and missing files cleanly', () => {
  assert.throws(() => GeoIpReader.fromBuffer(Buffer.from('not an mmdb')), /Invalid MMDB buffer/);
  assert.throws(() => GeoIpReader.openFile('/nonexistent/file.mmdb'), /Failed to open MMDB file/);
});

// --- minimal in-memory MMDB (IPv4, 24-bit records, one record for 1.0.0.0/8) ---------------------
const str = (s) => Buffer.concat([Buffer.from([(2 << 5) | Buffer.byteLength(s)]), Buffer.from(s)]);
const map = (entries) =>
  Buffer.concat([Buffer.from([(7 << 5) | entries.length]), ...entries.flatMap(([k, v]) => [str(k), v])]);
const uint = (type, value, bytes) => {
  const b = Buffer.alloc(bytes);
  b.writeUIntBE(value, 0, bytes);
  return Buffer.concat([Buffer.from([(type << 5) | bytes]), b]);
};
const uint16 = (v) => uint(5, v, 2);
const uint32 = (v) => uint(6, v, 4);
const uint64 = (v) => Buffer.concat([Buffer.from([8, 2]), Buffer.from(v.toString(16).padStart(16, '0'), 'hex')]);
const array = (items) => Buffer.concat([Buffer.from([items.length, 4]), ...items]);

function buildMmdb() {
  const nodeCount = 8;
  const record = (v) => Buffer.from([(v >> 16) & 255, (v >> 8) & 255, v & 255]);
  const empty = nodeCount;
  const dataPointer = nodeCount + 16; // data offset 0
  const bits = [0, 0, 0, 0, 0, 0, 0, 1]; // 1.x.x.x
  const tree = Buffer.concat(
    bits.map((bit, i) => {
      const next = i < 7 ? i + 1 : dataPointer;
      return bit === 0 ? Buffer.concat([record(next), record(empty)]) : Buffer.concat([record(empty), record(next)]);
    }),
  );
  const data = map([
    ['continent', map([['code', str('EU')]])],
    ['country', map([
      ['iso_code', str('DE')],
      ['names', map([['en', str('Germany')], ['de', str('Deutschland')], ['ja', str('ドイツ')]])],
    ])],
  ]);
  const meta = map([
    ['binary_format_major_version', uint16(2)],
    ['binary_format_minor_version', uint16(0)],
    ['build_epoch', uint64(1_700_000_000)],
    ['database_type', str('Test-Country')],
    ['description', map([['en', str('test')]])],
    ['ip_version', uint16(4)],
    ['languages', array([str('en')])],
    ['node_count', uint32(nodeCount)],
    ['record_size', uint16(24)],
  ]);
  return Buffer.concat([tree, Buffer.alloc(16), data, Buffer.from('\xab\xcd\xefMaxMind.com', 'latin1'), meta]);
}

test('fromBuffer, openFile and openFile({ mmap }) read the same database; locale picks names', async () => {
  const mmdb = buildMmdb();
  const dir = mkdtempSync(join(tmpdir(), 'ferro-geoip-'));
  const file = join(dir, 'test.mmdb');
  writeFileSync(file, mmdb);
  try {
    const readers = [GeoIpReader.fromBuffer(mmdb), GeoIpReader.openFile(file), GeoIpReader.openFile(file, { mmap: true })];
    for (const r of readers) {
      assert.equal(r.metadata.databaseType, 'Test-Country');
      assert.deepEqual(r.lookupCountry('1.2.3.4'), { isoCode: 'DE', name: 'Germany', continentCode: 'EU', isInEuropeanUnion: false });
      assert.equal(r.lookupCountry('9.9.9.9'), null);
    }
    assert.equal(GeoIpReader.fromBuffer(mmdb, { locale: 'de' }).lookupCountry('1.2.3.4').name, 'Deutschland');
    assert.equal(GeoIpReader.openFile(file, { mmap: true, locale: 'ja' }).lookupCountry('1.2.3.4').name, 'ドイツ');
    // No French name in the record: falls back to English.
    assert.equal(GeoIpReader.fromBuffer(mmdb, { locale: 'fr' }).lookupCountry('1.2.3.4').name, 'Germany');
    assert.throws(() => GeoIpReader.fromBuffer(mmdb, { locale: 'xx' }), /Unsupported locale/);
    assert.throws(() => GeoIpReader.openFile(join(dir, 'missing.mmdb'), { mmap: true }), /Failed to open MMDB file/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
