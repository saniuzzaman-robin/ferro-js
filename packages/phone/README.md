# @ferro-js/phone

Fast international phone number parser, validator & formatter for Node.js powered by Rust (`phonenumber`).

## Install

```bash
npm install @ferro-js/phone
```

## Usage

```js
import { parsePhone, isValidPhone, formatPhone } from '@ferro-js/phone';

isValidPhone('+8801711000000'); // => true
parsePhone('01711-000000', 'BD');
// => { valid: true, countryCode: 880, e164: '+8801711000000', ... }
formatPhone('01711000000', 'e164', 'BD'); // => '+8801711000000'
```
