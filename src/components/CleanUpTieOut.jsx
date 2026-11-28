import { Fragment, useEffect, useState } from 'react';
import Notice from './Notice.jsx';
import DateBox from './DateBox.jsx';
import { EntryLines, SOURCE_LABEL } from './JournalEntries.jsx';
import { api, useLedgerQuery } from '../lib/api.js';
import { formatCents } from '../lib/money.js';
import { addDays, formatDate, todayIso } from '../lib/dates.js';

const SECTIONS = {
  RECEIVABLE: {
    title: 'Accounts Receivable against A/R Aging',
    report: 'A/R Aging',
    empty: 'No Accounts Receivable account.',
    cause: 'Posted to Accounts Receivable without an invoice, payment or credit for the same amount, usually a journal entry.',
    fix: 'To fix one, void it and record it as an invoice, payment or credit memo for the customer, or move the amount to the right account with a journal entry.',
  },
  PAYABLE: {
    title: 'Accounts Payable against A/P Aging',
    report: 'A/P Aging',
    empty: 'No Accounts Payable account.',
    cause: 'Posted to Accounts Payable without a bill, bill payment or vendor credit for the same amount, usually a journal entry.',
    fix: 'To fix one, void it and record it as a bill, bill payment or vendor credit for the vendor, or move the amount to the right account with a journal entry.',
  },
  INVENTORY: {
    title: 'Inventory accounts against Inventory Valuation',
    report: 'Inventory Valuation',
    empty: 'No inventory asset account: no products are tracked as inventory.',
    cause: 'Posted to an inventory account without moving the same value of stock.',
    fix: 'To fix one, void it and record the stock with Adjust stock… in Sales › Products & Services, or move the amount to the right account with a journal entry.',
  },
};

function Section({ section }) {
  const [open, setOpen] = useState(null);
  const text = SECTIONS[section.kind];
  const showAccount = section.kind === 'INVENTORY';
  return (
    <section className="qb-panel">
      <div className="flex flex-wrap items-center gap-2 border-b border-qb-border px-3 py-2">
        <h3 className="text-sm font-semibold">{text.title}</h3>
        <span className={`text-xs ${section.agrees ? 'text-qb-ink-muted' : 'text-qb-negative'}`}>
          {section.accounts.length === 0 && section.agrees
            ? text.empty
            : section.differenceCents
              ? `Off by ${formatCents(section.differenceCents)}`
              : section.agrees
                ? 'They agree'
                : 'The totals agree, but the transactions below cancel each other out'}
        </span>
      </div>
      {section.accounts.length > 0 && (
        <table className="qb-grid">
          <thead>
            <tr>
              <th className="qb-grid-head">Account</th>
              <th className="qb-grid-head text-right">Balance Sheet</th>
            </tr>
          </thead>
          <tbody>
            {section.accounts.map((a) => (
              <tr key={a.accountId}>
                <td className="qb-grid-cell">{a.accountName}</td>
                <td className="qb-grid-cell num">{formatCents(a.balanceCents)}</td>
              </tr>
            ))}
            <tr className="font-semibold">
              <td className="qb-grid-cell">Total on the Balance Sheet</td>
              <td className="qb-grid-cell num">{formatCents(section.ledgerCents)}</td>
            </tr>
            <tr className="font-semibold">
              <td className="qb-grid-cell">{text.report} total</td>
              <td className="qb-grid-cell num">{formatCents(section.subledgerCents)}</td>
            </tr>
            <tr className="font-semibold">
              <td className="qb-grid-cell">Difference</td>
              <td className={`qb-grid-cell num ${section.differenceCents ? 'text-qb-negative' : ''}`}>{formatCents(section.differenceCents)}</td>
            </tr>
          </tbody>
        </table>
      )}
      {section.differences.length > 0 && (
        <>
          <div className="border-t border-qb-border px-3 py-2 text-xs text-qb-ink-muted">
            <span className="font-semibold text-qb-ink">Transactions behind the difference.</span> {text.cause} Click one to see its lines.
          </div>
          <table className="qb-grid">
            <thead>
              <tr>
                <th className="qb-grid-head">Date</th>
                <th className="qb-grid-head">Entry</th>
                <th className="qb-grid-head">Type</th>
                <th className="qb-grid-head">Name / memo</th>
                {showAccount && <th className="qb-grid-head">Account</th>}
                <th className="qb-grid-head text-right">On the account</th>
                <th className="qb-grid-head text-right">In {text.report}</th>
                <th className="qb-grid-head text-right">Difference</th>
              </tr>
            </thead>
            <tbody>
              {section.differences.map((d) => {
                const k = `${d.journalEntryId}:${d.accountName ?? ''}`;
                return (
                  <Fragment key={k}>
                    <tr className="cursor-pointer hover:bg-qb-row-hover" onClick={() => setOpen(open === k ? null : k)}>
                      <td className="qb-grid-cell">{formatDate(d.entryDate)}</td>
                      <td className="qb-grid-cell">
                        <button type="button" className="text-left" aria-expanded={open === k}>
                          {open === k ? '▾' : '▸'} #{d.entryNumber}
                        </button>
                      </td>
                      <td className="qb-grid-cell">{SOURCE_LABEL[d.sourceType] ?? d.sourceType}</td>
                      <td className="qb-grid-cell">
                        {[d.partyName, d.memo].filter(Boolean).join(' · ')}
                        {d.note === 'REVALUATION' && (
                          <span className="block text-xs text-qb-ink-muted">Currency revaluation: the aging report keeps invoices at their booked rate, and this reverses the next day. Nothing to fix.</span>
                        )}
                      </td>
                      {showAccount && <td className="qb-grid-cell">{d.accountName}</td>}
                      <td className="qb-grid-cell num">{formatCents(d.ledgerCents)}</td>
                      <td className="qb-grid-cell num">{formatCents(d.subledgerCents)}</td>
                      <td className="qb-grid-cell num">{formatCents(d.differenceCents)}</td>
                    </tr>
                    {open === k && (
                      <tr>
                        <td className="qb-grid-cell" colSpan={showAccount ? 8 : 7}>
                          <EntryLines entryId={d.journalEntryId} />
                        </td>
                      </tr>
                    )}
                  </Fragment>
                );
              })}
            </tbody>
          </table>
          {section.differences.some((d) => !d.note) && <p className="px-3 py-2 text-xs text-qb-ink-muted">{text.fix}</p>}
        </>
      )}
      {section.unexplainedCents !== 0 && (
        <p className="border-t border-qb-border px-3 py-2 text-xs text-qb-negative">
          {formatCents(section.unexplainedCents)} of the difference could not be traced to a transaction. Run Verify ledger integrity in Accounting › Audit Log.
        </p>
      )}
    </section>
  );
}

/** Clean Up Books › Subledgers vs. ledger: A/R, A/P and inventory beside their reports. Reads only. */
export default function CleanUpTieOut() {
  const [asOf, setAsOf] = useState(todayIso);
  const { data, error, reload } = useLedgerQuery(() => api.getSubledgerTieOut(asOf));
  useEffect(() => {
    if (asOf) reload();
  }, [asOf, reload]);

  return (
    <div className="flex flex-col gap-2">
      <section className="qb-panel flex flex-wrap items-end gap-3 px-3 py-2">
        <label className="flex flex-col gap-0.5 text-xs">
          <span className="font-semibold text-qb-ink-muted">As of</span>
          <DateBox className="qb-input" value={asOf} onChange={(e) => setAsOf(e.target.value)} />
        </label>
        <button type="button" className="qb-btn qb-btn-secondary h-row" onClick={() => setAsOf(addDays(todayIso().slice(0, 4) + '-01-01', -1))}>
          Last year end
        </button>
        <span className="pb-1 text-xs text-qb-ink-muted">This check only reads your books. It changes nothing.</span>
      </section>
      {error && <Notice kind="error" text={error} />}
      {data && (
        <Notice
          kind={data.tiesOut ? 'success' : 'info'}
          text={
            data.tiesOut
              ? `As of ${formatDate(data.asOf)}, receivables, payables and inventory each agree with their report.`
              : `As of ${formatDate(data.asOf)}, at least one account differs from its report. See the transactions listed below.`
          }
        />
      )}
      {data && data.sections.map((s) => <Section key={s.kind} section={s} />)}
    </div>
  );
}
