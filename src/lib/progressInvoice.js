// Arithmetic for the Progress invoice dialog: whole numbers only (quantities × 10,000, percent in
// parts per million, money in cents), the same rounding the backend uses, so the preview matches
// what posts.

const WHOLE_PPM = 1_000_000n;
const QUANTITY_SCALE = 10_000n;

/** Round half up of a × b / d, for non-negative whole numbers. */
function mulDivRound(a, b, d) {
  return (BigInt(a) * BigInt(b) + BigInt(d) / 2n) / BigInt(d);
}

/** "30", "12.5" or "33.3333" → parts per million; null when it isn't a percent above 0 and up to 100. */
export function parsePercentPpm(text) {
  const m = /^\s*(\d{1,3})(?:\.(\d{1,4}))?\s*%?\s*$/.exec(text ?? '');
  if (!m) return null;
  const ppm = Number(m[1]) * 10_000 + Number((m[2] ?? '').padEnd(4, '0'));
  return ppm > 0 && ppm <= 1_000_000 ? ppm : null;
}

/**
 * The quantity (× 10,000) a percentage of the estimate takes from a line: its share, capped at
 * what is left. A sliver the rounding would leave that is too small to bill on its own goes with
 * this part, and a part that would bill nothing is left out, as the backend does.
 */
export function percentQuantityE4(line, ppm) {
  const wanted = mulDivRound(line.quantityE4, ppm, WHOLE_PPM);
  const left = BigInt(line.remainingQtyE4);
  let quantity = wanted < left ? wanted : left;
  if (left > quantity && mulDivRound(left - quantity, line.rateCents, QUANTITY_SCALE) === 0n) quantity = left;
  return quantity > 0n && mulDivRound(quantity, line.rateCents, QUANTITY_SCALE) > 0n ? Number(quantity) : 0;
}

/** What a quantity (× 10,000) bills at a rate in cents. */
export function partAmountCents(quantityE4, rateCents) {
  return Number(mulDivRound(quantityE4, rateCents, QUANTITY_SCALE));
}
