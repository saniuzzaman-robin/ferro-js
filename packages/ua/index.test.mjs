import assert from 'node:assert/strict';
import test from 'node:test';
import { isBot, parseUserAgent } from './index.js';

test('parseUserAgent identifies modern desktop & mobile browsers accurately', () => {
  const chrome = parseUserAgent(
    'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.6099.109 Safari/537.36',
  );
  assert.equal(chrome.browser, 'Chrome');
  assert.equal(chrome.browserVersion, '120.0.6099.109');
  assert.equal(chrome.os, 'macOS');
  assert.equal(chrome.osVersion, '10.15.7');
  assert.equal(chrome.deviceType, 'desktop');
  assert.equal(chrome.isBot, false);

  const edge = parseUserAgent(
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36 Edg/125.0.2535.67',
  );
  assert.equal(edge.browser, 'Edge');
  assert.equal(edge.os, 'Windows');
  assert.equal(edge.osVersion, '10/11');

  const mobile = parseUserAgent(
    'Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1',
  );
  assert.equal(mobile.browser, 'Safari');
  assert.equal(mobile.os, 'iOS');
  assert.equal(mobile.deviceType, 'mobile');
});

test('isBot and parseUserAgent detect search & AI crawlers', () => {
  for (const [ua, expectedBot] of [
    ['Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)', 'Googlebot'],
    ['Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko); compatible; GPTBot/1.1', 'GPTBot'],
    ['Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; ClaudeBot/1.0)', 'ClaudeBot'],
  ]) {
    assert.equal(isBot(ua), true);
    const parsed = parseUserAgent(ua);
    assert.equal(parsed.isBot, true);
    assert.equal(parsed.botName, expectedBot);
    assert.equal(parsed.deviceType, 'bot');
  }
});

test('Safari without a Version/ token has no version instead of reporting the WebKit build', () => {
  const r = parseUserAgent('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Safari/605.1.15');
  assert.equal(r.browser, 'Safari');
  assert.equal(r.browserVersion, undefined);
});
