import assert from 'node:assert/strict';
import http from 'node:http';
import test from 'node:test';
import { HttpClient } from './index.js';

test('HttpClient handles GET, POST, and multi-threaded requestBatch against local server', async () => {
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => {
      const body = Buffer.concat(chunks).toString('utf8');
      res.writeHead(200, { 'content-type': 'application/json', 'x-echo-method': req.method });
      res.end(JSON.stringify({ url: req.url, method: req.method, body }));
    });
  });

  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  const baseUrl = `http://127.0.0.1:${port}`;

  try {
    const client = new HttpClient({ baseUrl, timeoutMs: 5000 });

    const getRes = await client.get('/hello');
    assert.equal(getRes.status, 200);
    assert.equal(getRes.ok, true);
    assert.deepEqual(JSON.parse(getRes.body.toString('utf8')), {
      url: '/hello',
      method: 'GET',
      body: '',
    });

    const postRes = await client.post('/submit', '{"ok":true}', {
      'content-type': 'application/json',
    });
    assert.equal(postRes.status, 200);
    assert.equal(JSON.parse(postRes.body.toString('utf8')).body, '{"ok":true}');

    const batchReqs = Array.from({ length: 20 }, (_, i) => ({ url: `/item/${i}` }));
    const batchRes = await client.requestBatch(batchReqs, { concurrency: 10 });
    assert.equal(batchRes.length, 20);
    for (let i = 0; i < 20; i++) {
      assert.equal(batchRes[i].index, i);
      assert.equal(batchRes[i].error, undefined);
      assert.equal(JSON.parse(batchRes[i].response.body.toString('utf8')).url, `/item/${i}`);
    }
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
});
