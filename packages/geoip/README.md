# @ferro-js/geoip

Fast, low-RAM MaxMind (`.mmdb`) GeoIP2/GeoLite2 reader for Node.js powered by Rust (`maxminddb`).

## Install

```bash
npm install @ferro-js/geoip
```

## Usage

```js
import { GeoIpReader } from '@ferro-js/geoip';

const reader = GeoIpReader.openFile('/path/to/GeoLite2-Country.mmdb');
const country = reader.lookupCountry('8.8.8.8');
// => { isoCode: 'US', name: 'United States', continentCode: 'NA', isInEuropeanUnion: false }
```
