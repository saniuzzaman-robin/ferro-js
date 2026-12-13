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

async function withServer(handler, fn) {
  const server = http.createServer(handler);
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  try {
    return await fn(`http://127.0.0.1:${port}`, port);
  } finally {
    server.closeAllConnections?.();
    await new Promise((resolve) => server.close(resolve));
  }
}

const readBody = (req) =>
  new Promise((resolve) => {
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => resolve(Buffer.concat(chunks)));
  });

test('only idempotent methods are retried unless retryNonIdempotent is set', async () => {
  const hits = { GET: 0, POST: 0 };
  await withServer(
    (req, res) => {
      hits[req.method] = (hits[req.method] ?? 0) + 1;
      req.resume();
      res.writeHead(503).end('busy');
    },
    async (baseUrl) => {
      const client = new HttpClient({ baseUrl, retries: 2, retryDelayMs: 5 });
      assert.equal((await client.get('/x')).status, 503);
      assert.equal(hits.GET, 3);
      assert.equal((await client.post('/x', 'body')).status, 503);
      assert.equal(hits.POST, 1);

      const eager = new HttpClient({ baseUrl, retries: 2, retryDelayMs: 5, retryNonIdempotent: true });
      assert.equal((await eager.post('/x', 'body')).status, 503);
      assert.equal(hits.POST, 4);
    },
  );
});

test('Retry-After is honoured and capped by maxRetryDelayMs', async () => {
  let hits = 0;
  await withServer(
    (req, res) => {
      hits += 1;
      if (hits === 1) return res.writeHead(429, { 'retry-after': '1' }).end();
      res.writeHead(200).end('ok');
    },
    async (baseUrl) => {
      const client = new HttpClient({ baseUrl, retries: 1, retryDelayMs: 5 });
      const t0 = Date.now();
      assert.equal((await client.get('/r')).status, 200);
      assert.ok(Date.now() - t0 >= 900, `waited ${Date.now() - t0}ms`);

      hits = 0;
      const capped = new HttpClient({ baseUrl, retries: 1, retryDelayMs: 5, maxRetryDelayMs: 100 });
      const t1 = Date.now();
      assert.equal((await capped.get('/r')).status, 200);
      assert.ok(Date.now() - t1 < 800, `waited ${Date.now() - t1}ms`);
    },
  );
});

test('headers merge case-insensitively and duplicates are rejected', async () => {
  await withServer(
    async (req, res) => {
      await readBody(req);
      res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(req.headers));
    },
    async (baseUrl) => {
      const client = new HttpClient({ baseUrl, headers: { 'X-Default': 'a', 'X-Override': 'default' } });
      const custom = await client.postJson('/h', { a: 1 }, { 'Content-Type': 'application/vnd.api+json', 'x-override': 'request' });
      assert.equal(custom.data['content-type'], 'application/vnd.api+json');
      assert.equal(custom.data['x-override'], 'request');
      assert.equal(custom.data['x-default'], 'a');
      assert.equal((await client.postJson('/h', {})).data['content-type'], 'application/json');
      await assert.rejects(client.get('/h', { 'X-A': '1', 'x-a': '2' }), (e) => e.code === 'HTTP_INVALID_HEADER');
    },
  );
});

test('maxResponseBytes defaults to 50 MB and 0 disables it', async () => {
  await withServer(
    (req, res) => {
      if (req.url === '/huge') {
        // Advertise 60 MB; the client must refuse before reading it.
        res.writeHead(200, { 'content-length': String(60 * 1024 * 1024) });
        res.write('x');
        setTimeout(() => res.destroy(), 50);
        return;
      }
      res.writeHead(200).end(Buffer.alloc(2 * 1024 * 1024, 1));
    },
    async (baseUrl) => {
      const client = new HttpClient({ baseUrl });
      await assert.rejects(client.get('/huge'), (e) => e.code === 'HTTP_MAX_RESPONSE_BYTES' && /maxResponseBytes/.test(e.message));
      assert.equal((await client.get('/big')).body.length, 2 * 1024 * 1024);
      await assert.rejects(new HttpClient({ baseUrl, maxResponseBytes: 1024 }).get('/big'), (e) => e.code === 'HTTP_MAX_RESPONSE_BYTES');
      await assert.rejects(client.request({ url: '/big', maxResponseBytes: 1024 }), (e) => e.code === 'HTTP_MAX_RESPONSE_BYTES');
      assert.equal((await client.request({ url: '/big', maxResponseBytes: 0 })).body.length, 2 * 1024 * 1024);
      assert.throws(() => new HttpClient({ maxResponseBytes: -1 }), /maxResponseBytes/);
    },
  );
});

test('requestJson returns null for empty/204 bodies and reports the status on parse errors', async () => {
  await withServer(
    (req, res) => {
      if (req.url === '/empty') return res.writeHead(200).end();
      if (req.url === '/204') return res.writeHead(204).end();
      if (req.url === '/bad') return res.writeHead(502, { 'content-type': 'text/html' }).end('<html>bad gateway</html>');
      res.writeHead(200).end('{"ok":true}');
    },
    async (baseUrl) => {
      const client = new HttpClient({ baseUrl });
      assert.equal((await client.getJson('/empty')).data, null);
      const nc = await client.requestJson({ url: '/204', method: 'DELETE' });
      assert.deepEqual([nc.status, nc.data], [204, null]);
      await assert.rejects(client.getJson('/bad'), (e) => e.code === 'HTTP_JSON_PARSE' && e.status === '502' && /HTTP 502/.test(e.message));
      assert.deepEqual((await client.getJson('/ok')).data, { ok: true });
    },
  );
});

test('restrictToBaseOrigin blocks other origins and cross-origin redirects', async () => {
  await withServer(
    (req, res) => {
      if (req.url === '/redir') return res.writeHead(302, { location: 'http://localhost:9/elsewhere' }).end();
      res.writeHead(200).end('ok');
    },
    async (baseUrl) => {
      assert.throws(() => new HttpClient({ restrictToBaseOrigin: true }), /requires baseUrl/);
      const client = new HttpClient({ baseUrl, restrictToBaseOrigin: true });
      assert.equal((await client.get('/fine')).status, 200);
      assert.equal((await client.get(`${baseUrl}/also-fine`)).status, 200);
      await assert.rejects(client.get('http://example.invalid/steal?token=abc'), (e) => e.code === 'HTTP_ORIGIN_RESTRICTED' && !/token=abc/.test(e.message));
      const redirected = await client.get('/redir');
      assert.equal(redirected.status, 302); // not followed
      // Without the restriction the redirect is followed (and fails to connect).
      await assert.rejects(new HttpClient({ baseUrl }).get('/redir'), (e) => e.code === 'HTTP_CONNECT' || e.code === 'HTTP_REQUEST');
    },
  );
});

test('error messages never contain credentials or query strings', async () => {
  const client = new HttpClient({ timeoutMs: 2000, connectTimeoutMs: 500 });
  await assert.rejects(client.get('http://user:hunter2@127.0.0.1:1/path?token=SECRET#frag'), (e) => {
    // Windows retries a refused connect until the connect timeout, so it reports a timeout.
    const expected = process.platform === 'win32' ? /^HTTP_(CONNECT|REQUEST|TIMEOUT)$/ : /^HTTP_(CONNECT|REQUEST)$/;
    assert.match(e.code, expected);
    assert.doesNotMatch(e.message, /hunter2|SECRET|user:|frag/);
    assert.match(e.message, /127\.0\.0\.1:1\/path/);
    return true;
  });
  await assert.rejects(client.get('not a url?token=SECRET'), (e) => e.code === 'HTTP_INVALID_URL' && !/SECRET/.test(e.message));
});

test('non-UTF-8 header values are kept (decoded as Latin-1)', async () => {
  await withServer(
    (req, res) => {
      res.setHeader('x-latin', Buffer.from('caf\xe9', 'latin1').toString('latin1'));
      res.writeHead(200).end('ok');
    },
    async (baseUrl) => {
      const res = await new HttpClient({ baseUrl }).get('/');
      assert.equal(res.headers['x-latin'], 'café');
    },
  );
});

test('AbortSignal cancels in-flight and pre-aborted requests', async () => {
  await withServer(
    (req) => {
      req.resume(); // never respond
    },
    async (baseUrl) => {
      const client = new HttpClient({ baseUrl, timeoutMs: 10_000 });
      const controller = new AbortController();
      const pending = client.request({ url: '/slow', signal: controller.signal });
      setTimeout(() => controller.abort(), 100);
      const t0 = Date.now();
      await assert.rejects(pending, (e) => e.code === 'ABORT_ERR' && e.name === 'AbortError');
      assert.ok(Date.now() - t0 < 2000);

      const done = new AbortController();
      done.abort();
      await assert.rejects(client.requestJson({ url: '/slow', signal: done.signal }), (e) => e.code === 'ABORT_ERR');
      await assert.rejects(client.request({ url: '/slow', signal: {} }), (e) => e.code === 'HTTP_INVALID_SIGNAL');

      const batchController = new AbortController();
      setTimeout(() => batchController.abort(), 100);
      const [item] = await client.requestBatch([{ url: '/slow', signal: batchController.signal }]);
      assert.equal(item.code, 'ABORT_ERR');
    },
  );
});

test('query option, Buffer bodies and validation errors reject instead of throwing', async () => {
  await withServer(
    async (req, res) => {
      const body = await readBody(req);
      res.writeHead(200, { 'x-method': req.method, 'x-url': req.url }).end(body);
    },
    async (baseUrl) => {
      const client = new HttpClient({ baseUrl });
      const q = await client.request({ url: '/q?existing=1', query: { b: 'x y', a: '1' } });
      assert.equal(q.headers['x-url'], '/q?existing=1&a=1&b=x+y');
      const empty = await client.request({ url: '/e', query: {} });
      assert.equal(empty.headers['x-url'], '/e');
      const bytes = Buffer.from([0xff, 0x00, 0xfe]);
      for (const method of ['post', 'put', 'patch']) {
        const res = await client[method]('/bin', bytes);
        assert.equal(res.headers['x-method'], method.toUpperCase());
        assert.deepEqual(res.body, bytes);
      }
      const pending = client.get('');
      assert.ok(pending instanceof Promise);
      await assert.rejects(pending, (e) => e.code === 'HTTP_INVALID_URL');
      await assert.rejects(client.request({ url: '/x', method: 'NOT A METHOD' }), (e) => e.code === 'HTTP_INVALID_METHOD');
    },
  );
});

test('requests can go through an HTTP proxy', async () => {
  await withServer(
    (req, res) => {
      res.writeHead(200).end(`proxied:${req.url}`); // absolute-form URL when sent via a proxy
    },
    async (proxyUrl) => {
      const client = new HttpClient({ proxy: proxyUrl });
      const res = await client.get('http://upstream.invalid/hello');
      assert.equal(res.body.toString(), 'proxied:http://upstream.invalid/hello');
      assert.throws(() => new HttpClient({ proxy: 'not a proxy' }), /Invalid proxy URL/);
    },
  );
});

test('requestBatch reports per-item error codes', async () => {
  await withServer(
    (req, res) => res.writeHead(200).end('ok'),
    async (baseUrl) => {
      const client = new HttpClient({ baseUrl });
      const results = await client.requestBatch([{ url: '/a' }, { url: '' }, { url: '/b' }]);
      assert.deepEqual(results.map((r) => [r.index, r.response?.status, r.code]), [[0, 200, undefined], [1, undefined, 'HTTP_INVALID_URL'], [2, 200, undefined]]);
    },
  );
});

test('ca and useSystemCerts validate their input', () => {
  assert.throws(() => new HttpClient({ ca: 'not a pem' }), /Invalid `ca`|no PEM certificates/);
});

test('timeouts: client default, per-request override, and per-item batch timeouts', async () => {
  await withServer(
    (req, res) => {
      if (req.url === '/hang') return; // never answers
      res.writeHead(200).end('ok');
    },
    async (baseUrl) => {
      const client = new HttpClient({ baseUrl, timeoutMs: 150 });
      const started = Date.now();
      await assert.rejects(client.get('/hang'), (e) => e.code === 'HTTP_TIMEOUT');
      assert.ok(Date.now() - started < 3000, 'the default timeout applied');

      const patient = new HttpClient({ baseUrl, timeoutMs: 30000 });
      await assert.rejects(patient.request({ url: '/hang', timeoutMs: 100 }), (e) => e.code === 'HTTP_TIMEOUT');

      const results = await client.requestBatch([{ url: '/ok' }, { url: '/hang' }, { url: '/ok' }]);
      assert.deepEqual(results.map((r) => r.response?.status ?? r.code), [200, 'HTTP_TIMEOUT', 200]);
    },
  );
});

test('redirects are followed by default and returned as-is with followRedirects: false', async () => {
  await withServer(
    (req, res) => {
      if (req.url === '/old') return res.writeHead(302, { location: '/new' }).end();
      if (req.url === '/new') return res.writeHead(200).end('arrived');
      res.writeHead(404).end();
    },
    async (baseUrl) => {
      const followed = await new HttpClient({ baseUrl }).get('/old');
      assert.equal(followed.status, 200);
      const raw = await new HttpClient({ baseUrl, followRedirects: false }).get('/old');
      assert.equal(raw.status, 302);
      assert.equal(raw.headers.location ?? raw.headers.Location, '/new');
    },
  );
});
