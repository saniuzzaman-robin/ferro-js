import assert from 'node:assert/strict';
import test from 'node:test';
import { isBot, parseUserAgent } from './index.js';

test('parseUserAgent identifies desktop browser and OS', () => {
  const ua = parseUserAgent(
    'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36',
  );
  assert.equal(ua.name, 'Chrome');
  assert.equal(ua.os, 'Mac OSX');
  assert.equal(ua.isCrawler, false);
  assert.equal(isBot('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Chrome/120.0.0.0'), false);
});

test('isBot and parseUserAgent detect crawlers', () => {
  const botUa = 'Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)';
  assert.equal(isBot(botUa), true);
  const parsed = parseUserAgent(botUa);
  assert.equal(parsed.isCrawler, true);
  assert.equal(parsed.name, 'Googlebot');
});
