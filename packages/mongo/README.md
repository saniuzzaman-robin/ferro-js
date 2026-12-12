# @ferro-js/mongo

High-throughput, multi-threaded MongoDB client with native Rust BSON decoding for Node.js (`mongodb` + `tokio`).

## Install

```bash
npm install @ferro-js/mongo
```

## Usage

```js
import { MongoClient } from '@ferro-js/mongo';

const mongo = await MongoClient.connect('mongodb://127.0.0.1:27017', { maxPoolSize: 32 });
await mongo.insertOne('mydb', 'users', { name: 'Alice', role: 'admin' });
const users = await mongo.find('mydb', 'users', { role: 'admin' }, { limit: 10 });
```
