import test from 'node:test';
import assert from 'node:assert/strict';
import { parsePercentPpm, partAmountCents, percentQuantityE4 } from './progressInvoice.js';

test('percent text reads as parts per million without floats', () => {
  assert.equal(parsePercentPpm('30'), 300_000);
  assert.equal(parsePercentPpm(' 12.5 % '), 125_000);
  assert.equal(parsePercentPpm('33.3333'), 333_333);
  assert.equal(parsePercentPpm('100'), 1_000_000);
  assert.equal(parsePercentPpm('0.29'), 2_900);
  for (const bad of ['', '0', '100.5', '101', '-5', 'abc', '1.23456', null]) assert.equal(parsePercentPpm(bad), null, String(bad));
});

test('a percentage takes its share of a line, capped at what is left', () => {
  const line = { quantityE4: 30_000, remainingQtyE4: 30_000, rateCents: 3_333 };
  assert.equal(percentQuantityE4(line, 300_000), 9_000);
  assert.equal(percentQuantityE4({ quantityE4: 30_000, remainingQtyE4: 6_000, rateCents: 3_333 }, 500_000), 6_000);
  assert.equal(percentQuantityE4({ quantityE4: 10_000, remainingQtyE4: 0, rateCents: 3_333 }, 500_000), 0);
  // A third of 1 at 20.00, three times: the last part takes the 0.0001 that could not be billed alone.
  const one = (remainingQtyE4) => ({ quantityE4: 10_000, remainingQtyE4, rateCents: 2_000 });
  assert.equal(percentQuantityE4(one(10_000), 333_333), 3_333);
  assert.equal(percentQuantityE4(one(6_667), 333_333), 3_333);
  assert.equal(percentQuantityE4(one(3_334), 333_333), 3_334);
  // What is left bills nothing: there is no part to invoice.
  assert.equal(percentQuantityE4(one(1), 1_000_000), 0);
});

test('a part bills quantity times rate, rounded half up like the backend', () => {
  assert.equal(partAmountCents(3_000, 1_000_000), 300_000);
  assert.equal(partAmountCents(9_000, 3_333), 3_000); // 29.997
  assert.equal(partAmountCents(15_000, 3_333), 5_000); // 49.995
  assert.equal(partAmountCents(10_000, 29), 29);
});
