import { useEffect, useState } from 'react';
import DateBox from './DateBox.jsx';
import { api, errorText } from '../lib/api.js';
import { formatCents, formatQuantity, parseQuantityE4 } from '../lib/money.js';
import { addDays, todayIso } from '../lib/dates.js';
import { parsePercentPpm, partAmountCents, percentQuantityE4 } from '../lib/progressInvoice.js';

/**
 * Invoice part of an estimate: a percentage of it, or a quantity of each line. Shows what each line
 * has had invoiced and what is left; `onDone(invoice)` after the invoice posts.
 */
export default function ProgressInvoiceDialog({ estimate, onClose, onDone }) {
  const [progress, setProgress] = useState(null);
  const [error, setError] = useState(null);
  const [by, setBy] = useState('percent');
  const [percent, setPercent] = useState('');
  const [qty, setQty] = useState({});
  const [issueDate, setIssueDate] = useState(todayIso);
  const [dueDate, setDueDate] = useState(() => addDays(todayIso(), 30));
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    api.getEstimateProgress(estimate.id).then(setProgress, (err) => setError(errorText(err)));
  }, [estimate.id]);
  useEffect(() => {
    const onKey = (e) => e.key === 'Escape' && !saving && onClose();
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose, saving]);

  const lines = progress?.lines ?? [];
  const ppm = parsePercentPpm(percent);
  // Blank or zero leaves a line for a later invoice.
  const typed = (l) => (/^\s*0*(\.0*)?\s*$/.test(qty[l.estimateLineId] ?? '') ? 0 : parseQuantityE4(qty[l.estimateLineId]));
  const taking = (l) => (by === 'percent' ? (ppm ? percentQuantityE4(l, ppm) : 0) : typed(l));
  const badLine = by === 'lines' ? lines.find((l) => typed(l) === null || typed(l) < 0 || typed(l) > l.remainingQtyE4) : null;
  const total = lines.reduce((sum, l) => sum + (taking(l) > 0 ? partAmountCents(taking(l), l.rateCents) : 0), 0);
  const ready = !progress?.blocked && !badLine && total > 0 && issueDate && dueDate && (by === 'lines' || ppm);

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      const input =
        by === 'percent'
          ? { issueDate, dueDate, percentPpm: ppm }
          : { issueDate, dueDate, takes: lines.filter((l) => typed(l) > 0).map((l) => ({ estimateLineId: l.estimateLineId, quantityE4: typed(l) })) };
      onDone(await api.createProgressInvoice(estimate.id, input));
    } catch (err) {
      setError(errorText(err));
      setSaving(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/30" role="dialog" aria-modal="true" aria-label={`Progress invoice for estimate ${estimate.estimateNumber}`}>
      <div className="qb-panel flex max-h-[90vh] w-[760px] max-w-[96vw] flex-col gap-2 overflow-auto p-3 shadow-panel">
        <h2 className="text-md font-semibold">
          Progress invoice for estimate #{estimate.estimateNumber} · {estimate.customerName}
        </h2>
        {progress && (
          <p className="text-xs text-qb-ink-muted">
            Estimate {formatCents(progress.subtotalCents)} before tax · invoiced so far {formatCents(progress.invoicedCents)} in {progress.invoices.length}{' '}
            {progress.invoices.length === 1 ? 'invoice' : 'invoices'} · left {formatCents(progress.remainingCents)}
          </p>
        )}
        {progress?.blocked && <p className="text-sm text-qb-negative">{progress.blocked.replace(/^[A-Z_]+: /, '')}</p>}
        {error && (
          <p className="text-sm text-qb-negative" role="alert">
            {error}
          </p>
        )}
        {progress && !progress.blocked && (
          <>
            <div className="flex flex-wrap items-end gap-3">
              <fieldset className="flex items-center gap-3 text-sm">
                <legend className="sr-only">How to choose the part</legend>
                <label className="flex items-center gap-1">
                  <input type="radio" name="progress-by" checked={by === 'percent'} onChange={() => setBy('percent')} />
                  A percentage of the estimate
                </label>
                <label className="flex items-center gap-1">
                  <input type="radio" name="progress-by" checked={by === 'lines'} onChange={() => setBy('lines')} />
                  By line
                </label>
              </fieldset>
              {by === 'percent' && (
                <label className="flex items-center gap-1 text-sm">
                  <span className="font-semibold text-qb-ink-muted">Percent</span>
                  <input
                    className={`qb-input w-[80px] text-right ${percent && !ppm ? 'border-qb-negative' : ''}`}
                    inputMode="decimal"
                    autoFocus
                    value={percent}
                    onChange={(e) => setPercent(e.target.value)}
                    aria-label="Percent of the estimate"
                  />
                  %
                </label>
              )}
              <label className="flex flex-col gap-0.5 text-xs">
                <span className="font-semibold text-qb-ink-muted">Invoice date</span>
                <DateBox className="qb-input" value={issueDate} onChange={(e) => setIssueDate(e.target.value)} />
              </label>
              <label className="flex flex-col gap-0.5 text-xs">
                <span className="font-semibold text-qb-ink-muted">Due</span>
                <DateBox className="qb-input" value={dueDate} onChange={(e) => setDueDate(e.target.value)} />
              </label>
            </div>
            <table className="qb-grid">
              <thead>
                <tr>
                  <th className="qb-grid-head">Line</th>
                  <th className="qb-grid-head text-right">Estimate</th>
                  <th className="qb-grid-head text-right">Invoiced</th>
                  <th className="qb-grid-head text-right">Left</th>
                  <th className="qb-grid-head text-right">This invoice</th>
                  <th className="qb-grid-head text-right">Amount</th>
                </tr>
              </thead>
              <tbody>
                {lines.map((l) => {
                  const take = taking(l);
                  const wrong = by === 'lines' && (take === null || take > l.remainingQtyE4);
                  return (
                    <tr key={l.estimateLineId} className="qb-grid-row">
                      <td className="qb-grid-cell">{l.description}</td>
                      <td className="qb-grid-cell num">
                        {formatQuantity(l.quantityE4)} × {formatCents(l.rateCents)}
                      </td>
                      <td className="qb-grid-cell num">{formatQuantity(l.invoicedQtyE4)}</td>
                      <td className="qb-grid-cell num">{formatQuantity(l.remainingQtyE4)}</td>
                      <td className="qb-grid-cell num">
                        {by === 'lines' ? (
                          <input
                            className={`qb-input w-[90px] text-right ${wrong ? 'border-qb-negative' : ''}`}
                            inputMode="decimal"
                            disabled={l.remainingQtyE4 === 0}
                            aria-label={`Quantity to invoice, ${l.description}`}
                            value={qty[l.estimateLineId] ?? ''}
                            onChange={(e) => setQty((q) => ({ ...q, [l.estimateLineId]: e.target.value }))}
                          />
                        ) : (
                          formatQuantity(take)
                        )}
                      </td>
                      <td className="qb-grid-cell num">{take > 0 ? formatCents(partAmountCents(take, l.rateCents)) : ''}</td>
                    </tr>
                  );
                })}
                <tr className="font-semibold">
                  <td className="qb-grid-cell" colSpan={5}>
                    This invoice, before tax
                  </td>
                  <td className="qb-grid-cell num">{formatCents(total)}</td>
                </tr>
              </tbody>
            </table>
            {badLine && <p className="text-sm text-qb-negative">Enter a quantity from 0 up to what is left on each line.</p>}
            {by === 'percent' && percent && !ppm && <p className="text-sm text-qb-negative">Enter a percentage above 0 and up to 100.</p>}
          </>
        )}
        <div className="flex justify-end gap-2">
          <button type="button" className="qb-btn qb-btn-secondary" onClick={onClose} disabled={saving}>
            Cancel
          </button>
          <button type="button" className="qb-btn qb-btn-primary" disabled={!ready || saving} onClick={save}>
            {saving ? 'Creating…' : 'Create invoice'}
          </button>
        </div>
      </div>
    </div>
  );
}
