# Progress invoicing (gaps row C3)

Today an estimate becomes one invoice for its whole amount. A job billed in stages (a deposit,
then a part at each milestone) has to go through a sales order, which bills by quantity only, or
be invoiced by hand with nothing tracking what is left. This note covers invoicing an estimate
directly in several invoices, by percentage or by line.

## What changes for the user

- An open estimate gets **Progress invoice…**. The dialog offers two ways to choose the part:
  a **percentage of the estimate** (every line at that percent of its quantity), or **by line**
  (a quantity for each line). It shows what each line has had invoiced and what is left, and the
  amount the new invoice will come to.
- Saving posts an ordinary invoice for that part and records which estimate lines it took.
- The estimate shows as **Partly invoiced** until nothing is left, then **Invoiced**.
- Voiding a progress invoice gives its part back to the estimate. Editing one keeps the lines
  that still match the estimate.
- **Progress Invoices vs. Estimates** lists each invoice under its estimate, with its amount and
  percent of the estimate.

## How an estimate links to its invoices

Before: one link, on the estimate (`estimates.converted_to_invoice_id`, unique, set together with
status `CONVERTED`). That stays as it is for an estimate invoiced whole.

Added: `estimate_progress`, one row per estimate line per invoice, holding the quantity and the
amount the invoice took from that line. An estimate invoiced in parts never becomes `CONVERTED`;
its state is worked out from the rows:

| State | Meaning |
|---|---|
| `NONE` | no live progress invoice |
| `PARTLY` | at least one live progress invoice, and some line has quantity left |
| `FULLY` | every priced line's quantity is invoiced |

"Live" means the invoice is not voided. So a void needs no bookkeeping: the row stays, stops
counting, and the quantity is available again. This is the pattern billable costs use
(`billed_costs`), chosen over the stored counter sales orders keep because estimate lines are
frozen by a trigger and should stay frozen.

The two ways of invoicing don't mix. Once an estimate has a live progress invoice, converting it
whole, turning it into a sales order, or marking it rejected is refused; the rest is invoiced
with another progress invoice. A trigger enforces this beside the Rust check.

## Amounts

An invoice line must satisfy `amount = round(quantity × rate)`, so a part is always a quantity of
the estimate line at the estimate's rate: 30% of a line of 1 at 10,000.00 is a quantity of 0.3,
which is 3,000.00. Quantities are `i64` × 10,000 and the percentage is parts per million, worked
with `ledger::mul_div_round`. Tracking is by quantity, so the parts of a line always add up to its
quantity exactly; their amounts can differ from the estimate line's amount by a cent of rounding
when the rate times a fractional quantity doesn't come out even. The row keeps the amount the
invoice really billed, and the report adds those up.

Rounding a share can leave a sliver of a line (0.0001 of it). If that sliver would bill 0.00 on
its own, a percentage invoice takes it together with the part before it, and a line counts as
finished once what is left would bill nothing, so an estimate can always be invoiced to the end.

A trigger refuses a row that would take a line past its quantity, so two invoices can't over-bill
a line even if a caller skips the Rust check.

## What a progress invoice carries

The estimate's customer, the chosen lines (item, description, rate, account, class, taxable), its
sales tax rate, and its rep, shipping and header details. It does not carry subtotal lines. An
estimate with a discount or a percent charge can't be progress invoiced yet, because neither has
an obvious share per part; it can still be invoiced whole or through a sales order. Lines priced
at 0.00 have nothing to invoice and are left out.

## Posting

`progress_invoicing.rs` builds an `InvoiceInput` and hands it to
`invoices::write_invoice_carrying`, which posts through `ledger::post_entry_in_tx` like every
other invoice. The link rows are written in the same `begin_write` transaction. Nothing here
writes journal rows.

## Editing and condensing

- `edits::replace_invoice` voids the old invoice and writes a new one. A follow-up re-links the
  new invoice to the same estimate lines where it still has a line with the same item,
  description and rate, for that line's quantity (capped at what the estimate line has left).
  A line edited beyond recognition goes back to the estimate.
- `estimate_progress` joins `condense::TRANSACTION_TABLES`, so an estimate and its progress
  invoices are kept or condensed together.

## Schema

One migration (number claimed in the PR): the `estimate_progress` table, an index by invoice, a
trigger that refuses changes to a row, the over-billing trigger, and the trigger that refuses
`CONVERTED` or `REJECTED` on an estimate with a live progress invoice. No existing table or row
changes, so an older company file opens the same and loses nothing.

## Tests

| Accept | Test |
|---|---|
| Invoiced by percentage in several invoices, remainder tracked | `progress_invoicing::tests::an_estimate_is_invoiced_by_percentage_until_nothing_is_left` |
| Invoiced by line | `progress_invoicing::tests::lines_are_invoiced_by_quantity_and_cannot_be_over_billed` |
| Void and edit | `progress_invoicing::tests::voiding_gives_the_part_back_and_an_edit_keeps_matching_lines` |
| The two ways don't mix | `progress_invoicing::tests::whole_conversion_and_progress_do_not_mix` |
| Report shows each part | `job_reports::tests::progress_invoices_list_each_part_under_its_estimate` |
