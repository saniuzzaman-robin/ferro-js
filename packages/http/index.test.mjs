import assert from 'node:assert/strict';
import http from 'node:http';
import test from 'node:test';
import { HttpClient } from './index.js';

test('HttpClient handles GET/POST JSON, Set-Cookie preservation, retries, maxResponseBytes, and requestBatch', async () => {
  let flakyHits = 0;
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => {
      const body = Buffer.concat(chunks).toString('utf8');
      if (req.url === '/flaky') {
        flakyHits += 1;
        if (flakyHits === 1) {
          res.writeHead(503);
          res.end('try again');
          return;
        }
      }
      if (req.url === '/cookies') {
        res.writeHead(200, { 'set-cookie': ['a=1; Path=/', 'b=2; HttpOnly'] });
        res.end('ok');
        return;
      }
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ url: req.url, method: req.method, body }));
    });
  });

  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  const baseUrl = `http://127.0.0.1:${port}`;

  try {
    const client = new HttpClient({ baseUrl, timeoutMs: 5000, retries: 2, retryDelayMs: 10 });

    const jsonRes = await client.getJson('/hello');
    assert.equal(jsonRes.status, 200);
    assert.deepEqual(jsonRes.data, { url: '/hello', method: 'GET', body: '' });

    const postRes = await client.postJson('/submit', { ok: true });
    assert.equal(JSON.parse(postRes.data.body).ok, true);

    const cookieRes = await client.get('/cookies');
    assert.deepEqual(cookieRes.setCookies, ['a=1; Path=/', 'b=2; HttpOnly']);

    const flakyRes = await client.get('/flaky');
    assert.equal(flakyRes.status, 200);
    assert.equal(flakyHits, 2);

    await assert.rejects(
      () => client.request({ url: '/hello', maxResponseBytes: 5 }),
      /maxResponseBytes/,
    );

    const batchReqs = Array.from({ length: 20 }, (_, i) => ({ url: `/item/${i}` }));
    const batchRes = await client.requestBatch(batchReqs, { concurrency: 10 });
    assert.equal(batchRes.length, 20);
    for (let i = 0; i < 20; i++) {
      assert.equal(batchRes[i].index, i);
      assert.equal(JSON.parse(batchRes[i].response.body.toString('utf8')).url, `/item/${i}`);
    }
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
});
