# @ferro-js/geoip

[![npm](https://img.shields.io/npm/v/@ferro-js/geoip)](https://www.npmjs.com/package/@ferro-js/geoip) ![license](https://img.shields.io/npm/l/@ferro-js/geoip) ![node](https://img.shields.io/node/v/@ferro-js/geoip)

Fast, low-RAM MaxMind (`.mmdb`) GeoIP2/GeoLite2 reader for Node.js powered by Rust (`maxminddb`).

## Install

```bash
npm install @ferro-js/geoip
```

Requires Node.js >= 18. Prebuilt native binaries are installed automatically for macOS x64, macOS arm64, Linux x64 (glibc), Linux arm64 (glibc), Linux x64 (musl/Alpine), Windows x64, Linux arm64 (musl/Alpine), Windows arm64; no Rust toolchain or compiler is needed. ESM `import` and CommonJS `require` both work, and TypeScript types are included.

## Usage

You need a MaxMind `.mmdb` database (for example GeoLite2-Country, -City or -ASN). This package does not ship one.

```js
import { GeoIpReader } from '@ferro-js/geoip';

const reader = GeoIpReader.openFile('./GeoLite2-City.mmdb', { mmap: true, locale: 'en' });

reader.lookupCountry('8.8.8.8');
// { isoCode: 'US', name: 'United States', continentCode: 'NA', isInEuropeanUnion: false }

reader.lookupCity('2001:4860:4860::8888');
// { countryIsoCode, countryName, cityName, postalCode, latitude, longitude, timeZone }
```

Lookups return `null` when the address is not in the database and throw on malformed addresses.

### Choosing the database type

| Method | Needs | Returns |
| --- | --- | --- |
| `lookupCountry` | Country or City database | `CountryLookup` |
| `lookupCity` | City database | `CityLookup` |
| `lookupAsn` | ASN database | `AsnLookup` |
| `lookupRaw` | any `.mmdb` | the decoded record as plain JSON |

### Loading

- `GeoIpReader.openFile(path, { mmap, locale })` reads the file into memory, or memory-maps it with `mmap: true` so several processes share the pages. When using `mmap`, replace the database by renaming a new file over the old one; never rewrite it in place while it is open.
- `GeoIpReader.fromBuffer(buffer, { locale })` uses a `Buffer` without copying it. Do not modify the buffer afterwards.
- The `reader.metadata` and `reader.buildEpoch` getters describe the loaded database (type, IP version, build time).
- `locale` is one of `en` (default), `de`, `es`, `fr`, `ja`, `pt-BR`, `ru`, `zh-CN`; records without a name in that language fall back to English.

### Reloading a database

Readers are immutable. Build a new one and swap the reference:

```js
let reader = GeoIpReader.openFile(path);
setInterval(() => { reader = GeoIpReader.openFile(path); }, 24 * 3600_000);
```

## API reference

The complete TypeScript declarations shipped with the package (`index.d.ts`), including every option and its default:

```ts
export interface CountryLookup {
  isoCode?: string
  name?: string
  continentCode?: string
  isInEuropeanUnion: boolean
}
export interface CityLookup {
  countryIsoCode?: string
  countryName?: string
  cityName?: string
  postalCode?: string
  latitude?: number
  longitude?: number
  timeZone?: string
}
export interface AsnLookup {
  autonomousSystemNumber?: number
  autonomousSystemOrganization?: string
}
export interface GeoIpMetadata {
  /** Unix timestamp in seconds when the database was built. */
  buildEpoch: number
  databaseType: string
  ipVersion: number
  nodeCount: number
}
export interface GeoIpOptions {
  /**
   * `openFile` only: memory-map the file instead of reading it into memory, so the OS shares
   * and lazily pages it. Replace the database by renaming a new file over the old one; never
   * truncate or rewrite it in place while it is open (default: false).
   */
  mmap?: boolean
  /**
   * Language for `countryName` / `cityName` / `name`: `"en"` (default), `"de"`, `"es"`, `"fr"`,
   * `"ja"`, `"pt-BR"`, `"ru"` or `"zh-CN"`. Falls back to English when a record has no name in
   * that language.
   */
  locale?: string
}
/** Zero-V8-heap MaxMind `.mmdb` reader held in native Rust memory. */
export declare class GeoIpReader {
  /** Open a MaxMind `.mmdb` file from disk into Rust memory (or memory-mapped with `{ mmap: true }`). */
  static openFile(path: string, options?: GeoIpOptions | undefined | null): GeoIpReader
  /**
   * Load a MaxMind `.mmdb` database from a Node `Buffer` without copying it. The reader keeps the
   * buffer alive; do not modify the buffer afterwards.
   */
  static fromBuffer(buffer: Buffer, options?: GeoIpOptions | undefined | null): GeoIpReader
  /** Unix timestamp (seconds) when the loaded `.mmdb` database was built. */
  get buildEpoch(): number
  /** Full metadata of the loaded `.mmdb` database. */
  get metadata(): GeoIpMetadata
  /** Look up country information for an IPv4 or IPv6 address. */
  lookupCountry(ip: string): CountryLookup | null
  /** Look up city & geolocation information for an IPv4 or IPv6 address. */
  lookupCity(ip: string): CityLookup | null
  /** Look up ASN information (for GeoLite2-ASN databases). */
  lookupAsn(ip: string): AsnLookup | null
  /** Look up the raw decoded MMDB record as JSON (works for Country, City, ASN, or custom MMDBs). */
  lookupRaw(ip: string): any | null
}
```

## Behaviour changes in 0.3.0

- `fromBuffer` no longer copies the buffer: do not modify it while the reader is in use.
- `openFile` takes `{ mmap, locale }`: `mmap` memory-maps the database, `locale` picks the language of names.

## License

MIT
