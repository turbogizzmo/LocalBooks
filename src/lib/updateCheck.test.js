import test from 'node:test';
import assert from 'node:assert/strict';
import { FIRST_CHECK_MS, RECHECK_MS, shouldOffer } from './updateCheck.js';

test('a newer version is offered', () => {
  assert.equal(shouldOffer({ version: '0.17.2' }, null), true);
});

test('no update means nothing to offer', () => {
  assert.equal(shouldOffer(null, null), false);
  assert.equal(shouldOffer(undefined, '0.17.2'), false);
});

test('a version answered Later is not offered again, but the next one is', () => {
  assert.equal(shouldOffer({ version: '0.17.2' }, '0.17.2'), false);
  assert.equal(shouldOffer({ version: '0.17.3' }, '0.17.2'), true);
});

test('the check repeats several times a day while the app stays open', () => {
  assert.ok(FIRST_CHECK_MS < 60_000);
  assert.ok(RECHECK_MS >= 60 * 60 * 1000 && RECHECK_MS <= 24 * 60 * 60 * 1000);
});
