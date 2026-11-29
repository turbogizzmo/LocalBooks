import { test } from 'node:test';
import assert from 'node:assert/strict';
import { formatDate, periodRange, startsWithDate } from './dates.js';

test('the last twelve months are whole months ending with this one', () => {
  assert.deepEqual(periodRange('last12Months', '2026-11-09'), ['2025-12-01', '2026-11-30']);
  assert.deepEqual(periodRange('last12Months', '2026-12-31'), ['2026-01-01', '2026-12-31']);
  assert.deepEqual(periodRange('last12Months', '2024-02-10'), ['2023-03-01', '2024-02-29']);
});

test('a date shows month first, and text that is not a date is left alone', () => {
  assert.equal(formatDate('2026-10-13', { fourDigits: true }), '10/13/2026');
  assert.equal(formatDate('2026-10-13', { fourDigits: false }), '10/13/26');
  assert.equal(formatDate(''), '');
  assert.equal(formatDate(null), '');
  // A report's subtotal and total rows put their label in the first column, even a date column.
  assert.equal(formatDate('Total First Customer'), 'Total First Customer');
  assert.equal(formatDate('TOTAL'), 'TOTAL');
  assert.equal(startsWithDate('2026-10-13'), true);
  assert.equal(startsWithDate('2026-10-13T08:00:00Z'), true);
  assert.equal(startsWithDate('Total 2026'), false);
  assert.equal(startsWithDate(20261013), false);
});
