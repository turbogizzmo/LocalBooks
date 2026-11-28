//! Progress invoicing: an estimate invoiced in several invoices, by a percentage of the estimate or
//! by a quantity of each line (`docs/plans/progress-invoicing.md`).
//!
//! Each progress invoice is an ordinary invoice, posted by [`crate::invoices`] through the ledger.
//! What it took from the estimate is kept in `estimate_progress`: one row per estimate line per
//! invoice, with the quantity and the amount billed. A row counts while its invoice is not voided,
//! so what an estimate has left is always its lines' quantities less the live rows; a void gives
//! the part back with nothing rewritten.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::invoices::{InvoiceInput, InvoiceLineInput, InvoiceSummary};
use crate::ledger::{db_err, mul_div_round, quantity_amount, rollback, QUANTITY_SCALE};
use crate::money::Cents;

/// Parts per million in 100%.
const WHOLE_PPM: i64 = 1_000_000;

fn overflow() -> String {
    "EST_PROGRESS_OVERFLOW: amount out of range".to_string()
}

/// How much of one estimate line a progress invoice takes.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineTake {
    pub estimate_line_id: i64,
    /// Scaled by 10,000.
    pub quantity_e4: i64,
}

/// A progress invoice to make: either `percent_ppm` (that share of every line's quantity, of the
/// estimate as written) or `takes` (a quantity per line), not both.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressInvoiceInput {
    pub issue_date: NaiveDate,
    pub due_date: NaiveDate,
    #[serde(default)]
    pub percent_ppm: Option<i64>,
    #[serde(default)]
    pub takes: Vec<LineTake>,
}

/// One priced estimate line and how much of it is invoiced.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressLine {
    pub estimate_line_id: i64,
    pub line_number: i64,
    pub description: String,
    pub quantity_e4: i64,
    pub rate_cents: Cents,
    pub amount_cents: Cents,
    pub invoiced_qty_e4: i64,
    pub invoiced_cents: Cents,
    pub remaining_qty_e4: i64,
    /// What invoicing all that is left would bill.
    pub remaining_cents: Cents,
}

/// One live progress invoice of an estimate.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ProgressPart {
    pub invoice_id: i64,
    pub invoice_number: i64,
    pub issue_date: String,
    pub journal_entry_id: Option<i64>,
    /// The estimate lines' share on this invoice, before tax.
    pub amount_cents: Cents,
    /// The invoice total, tax included.
    pub total_cents: Cents,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EstimateProgress {
    pub estimate_id: i64,
    /// The priced lines' total, before tax.
    pub subtotal_cents: Cents,
    pub invoiced_cents: Cents,
    pub remaining_cents: Cents,
    pub lines: Vec<ProgressLine>,
    pub invoices: Vec<ProgressPart>,
    /// Why this estimate can't be progress invoiced (already invoiced whole, rejected, has a
    /// discount, …); `None` when it can.
    pub blocked: Option<String>,
}

/// SQL for an estimate's progress state, for a row of `estimates e`: `NONE`, `PARTLY` or `FULLY`.
/// A line has something left while its remaining quantity would bill at least a cent.
pub(crate) const STATE_SQL: &str = "CASE
    WHEN NOT EXISTS (SELECT 1 FROM estimate_progress p JOIN estimate_lines l ON l.id = p.estimate_line_id JOIN invoices i ON i.id = p.invoice_id
                     WHERE l.estimate_id = e.id AND i.is_voided = 0) THEN 'NONE'
    WHEN EXISTS (SELECT 1 FROM estimate_lines l
                 WHERE l.estimate_id = e.id AND l.percent_ppm IS NULL AND l.amount_cents > 0
                   AND ((l.quantity_e4 - COALESCE((SELECT SUM(p.quantity_e4) FROM estimate_progress p JOIN invoices i ON i.id = p.invoice_id
                                                   WHERE p.estimate_line_id = l.id AND i.is_voided = 0), 0)) * l.rate_cents + 5000) / 10000 > 0) THEN 'PARTLY'
    ELSE 'FULLY' END";

/// Whether the estimate has a progress invoice that is not voided.
pub(crate) async fn has_live(tx: &mut Transaction<'_, Sqlite>, estimate_id: i64) -> Result<bool, String> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM estimate_progress p JOIN estimate_lines l ON l.id = p.estimate_line_id JOIN invoices i ON i.id = p.invoice_id
                        WHERE l.estimate_id = ?1 AND i.is_voided = 0)",
    )
    .bind(estimate_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_err)
}

type LineRow = (i64, i64, String, i64, i64, i64, i64, Option<i64>, Option<i64>, bool, i64, i64);

/// The estimate's priced lines with what live progress invoices have taken from each.
async fn lines_of(conn: &mut sqlx::SqliteConnection, estimate_id: i64) -> Result<Vec<LineRow>, String> {
    sqlx::query_as(
        "SELECT l.id, l.line_number, l.description, l.quantity_e4, l.rate_cents, l.amount_cents, l.income_account_id, l.product_service_id, l.class_id, l.is_taxable,
                COALESCE((SELECT SUM(p.quantity_e4) FROM estimate_progress p JOIN invoices i ON i.id = p.invoice_id WHERE p.estimate_line_id = l.id AND i.is_voided = 0), 0),
                COALESCE((SELECT SUM(p.amount_cents) FROM estimate_progress p JOIN invoices i ON i.id = p.invoice_id WHERE p.estimate_line_id = l.id AND i.is_voided = 0), 0)
         FROM estimate_lines l
         WHERE l.estimate_id = ?1 AND l.percent_ppm IS NULL AND l.amount_cents > 0
         ORDER BY l.line_number",
    )
    .bind(estimate_id)
    .fetch_all(conn)
    .await
    .map_err(db_err)
}

/// Why an estimate can't be progress invoiced, or `None`.
async fn blocked(conn: &mut sqlx::SqliteConnection, estimate_id: i64) -> Result<Option<String>, String> {
    let header: Option<(String, i64, Option<i64>, bool)> = sqlx::query_as(
        "SELECT e.status, e.discount_cents, (SELECT o.order_number FROM sales_orders o WHERE o.estimate_id = e.id),
                EXISTS (SELECT 1 FROM estimate_lines l WHERE l.estimate_id = e.id AND l.percent_ppm IS NOT NULL)
         FROM estimates e WHERE e.id = ?1",
    )
    .bind(estimate_id)
    .fetch_optional(conn)
    .await
    .map_err(db_err)?;
    let (status, discount, order, has_charge) = header.ok_or_else(|| format!("EST_NOT_FOUND: estimate {estimate_id} does not exist"))?;
    Ok(if let Some(number) = order {
        Some(format!("EST_ORDERED: this estimate became sales order #{number}; invoice the order instead"))
    } else if status == "CONVERTED" {
        Some("EST_CONVERTED: this estimate has already been converted to an invoice".into())
    } else if status == "REJECTED" {
        Some("EST_REJECTED: a rejected estimate cannot be invoiced; mark it pending or accepted first".into())
    } else if discount != 0 {
        Some("EST_PROGRESS_DISCOUNT: this estimate has a discount, which can't be split across progress invoices yet. Invoice it whole, or turn it into a sales order".into())
    } else if has_charge {
        Some("EST_PROGRESS_CHARGE: this estimate has a percent charge, which can't be split across progress invoices yet. Invoice it whole, or turn it into a sales order".into())
    } else {
        None
    })
}

/// What an estimate has had invoiced in parts and what is left, line by line.
pub async fn progress(pool: &SqlitePool, estimate_id: i64) -> Result<EstimateProgress, String> {
    let mut conn = pool.acquire().await.map_err(db_err)?;
    let blocked = blocked(&mut conn, estimate_id).await?;
    let mut lines = Vec::new();
    let (mut subtotal, mut invoiced, mut remaining) = (0i64, 0i64, 0i64);
    for (id, line_number, description, quantity_e4, rate, amount, _, _, _, _, taken_qty, taken_cents) in lines_of(&mut conn, estimate_id).await? {
        let remaining_qty_e4 = quantity_e4.checked_sub(taken_qty).ok_or_else(overflow)?.max(0);
        let remaining_cents = if remaining_qty_e4 == 0 { 0 } else { quantity_amount(remaining_qty_e4, rate).ok_or_else(overflow)? };
        subtotal = subtotal.checked_add(amount).ok_or_else(overflow)?;
        invoiced = invoiced.checked_add(taken_cents).ok_or_else(overflow)?;
        remaining = remaining.checked_add(remaining_cents).ok_or_else(overflow)?;
        lines.push(ProgressLine {
            estimate_line_id: id,
            line_number,
            description,
            quantity_e4,
            rate_cents: Cents(rate),
            amount_cents: Cents(amount),
            invoiced_qty_e4: taken_qty,
            invoiced_cents: Cents(taken_cents),
            remaining_qty_e4,
            remaining_cents: Cents(remaining_cents),
        });
    }
    let invoices = sqlx::query_as(
        "SELECT i.id AS invoice_id, i.invoice_number, i.issue_date, i.journal_entry_id, SUM(p.amount_cents) AS amount_cents, i.total_cents
         FROM estimate_progress p JOIN estimate_lines l ON l.id = p.estimate_line_id JOIN invoices i ON i.id = p.invoice_id
         WHERE l.estimate_id = ?1 AND i.is_voided = 0
         GROUP BY i.id ORDER BY i.issue_date, i.invoice_number",
    )
    .bind(estimate_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(db_err)?;
    Ok(EstimateProgress {
        estimate_id,
        subtotal_cents: Cents(subtotal),
        invoiced_cents: Cents(invoiced),
        remaining_cents: Cents(remaining),
        lines,
        invoices,
        blocked,
    })
}

/// Creates and posts an invoice for part of an estimate and records what it took, atomically.
pub async fn create_progress_invoice(pool: &SqlitePool, estimate_id: i64, input: &ProgressInvoiceInput) -> Result<InvoiceSummary, String> {
    let mut tx = crate::ledger::begin_write(pool).await.map_err(db_err)?;
    match write(&mut tx, estimate_id, input).await {
        Ok(invoice_id) => {
            crate::ledger::commit_write(tx).await.map_err(db_err)?;
            crate::invoices::get_summary(pool, invoice_id).await
        }
        Err(err) => Err(rollback(tx, err).await),
    }
}

/// The invoice a progress invoice would post, without posting it: for the warnings every new
/// invoice gets (stock on hand, an overdue customer) before the user confirms.
pub async fn invoice_input(pool: &SqlitePool, estimate_id: i64, input: &ProgressInvoiceInput) -> Result<InvoiceInput, String> {
    let mut conn = pool.acquire().await.map_err(db_err)?;
    Ok(build(&mut conn, estimate_id, input).await?.0)
}

async fn write(tx: &mut Transaction<'_, Sqlite>, estimate_id: i64, input: &ProgressInvoiceInput) -> Result<i64, String> {
    let (mut invoice, billed) = build(tx, estimate_id, input).await?;
    // The estimate's rep, shipping and printed fields carry over to each of its invoices.
    let carried = crate::sales_lists::details_in_tx(tx, crate::sales_lists::SalesDoc::Estimate, estimate_id).await?;
    invoice.details = carried.clone();
    invoice.details.form_lines = Vec::new();
    let invoice_id = crate::invoices::write_invoice_carrying(tx, &invoice, &carried).await?;
    for (line_id, quantity, amount) in billed {
        link(tx, line_id, invoice_id, quantity, amount).await?;
    }
    Ok(invoice_id)
}

/// Checks the request against the estimate and what it has left, and builds the invoice with
/// what each estimate line gives it: (estimate line, quantity, amount).
async fn build(conn: &mut sqlx::SqliteConnection, estimate_id: i64, input: &ProgressInvoiceInput) -> Result<(InvoiceInput, Vec<(i64, i64, i64)>), String> {
    if let Some(why) = blocked(conn, estimate_id).await? {
        return Err(why);
    }
    let lines = lines_of(conn, estimate_id).await?;
    // (line, quantity to invoice now)
    let mut parts: Vec<(&LineRow, i64)> = Vec::new();
    match (input.percent_ppm, input.takes.is_empty()) {
        (Some(ppm), true) => {
            if !(1..=WHOLE_PPM).contains(&ppm) {
                return Err("EST_PROGRESS_PERCENT: the percentage must be more than 0 and at most 100".into());
            }
            for line in &lines {
                let left = line.3 - line.10;
                let wanted = mul_div_round(line.3, ppm, WHOLE_PPM).ok_or_else(overflow)?;
                let mut quantity = wanted.min(left);
                // Rounding the share can leave a sliver (0.0001 of a line) too small to bill on
                // its own; it goes with this part, so the line can always be finished.
                if left > quantity && quantity_amount(left - quantity, line.4).ok_or_else(overflow)? == 0 {
                    quantity = left;
                }
                if quantity > 0 && quantity_amount(quantity, line.4).ok_or_else(overflow)? > 0 {
                    parts.push((line, quantity));
                }
            }
        }
        (None, false) => {
            for take in &input.takes {
                let line = lines
                    .iter()
                    .find(|l| l.0 == take.estimate_line_id)
                    .ok_or_else(|| format!("EST_PROGRESS_BAD_LINE: line {} is not a priced line of this estimate", take.estimate_line_id))?;
                if parts.iter().any(|(l, _)| l.0 == line.0) {
                    return Err(format!("EST_PROGRESS_BAD_LINE: line {} is listed twice", line.1));
                }
                if take.quantity_e4 <= 0 {
                    return Err(format!("EST_PROGRESS_BAD_QUANTITY: line {} needs a quantity above zero", line.1));
                }
                let left = line.3 - line.10;
                if take.quantity_e4 > left {
                    return Err(format!(
                        "EST_OVER_INVOICED: line {} ({}) has {} left to invoice, not {}",
                        line.1,
                        line.2,
                        quantity_text(left),
                        quantity_text(take.quantity_e4)
                    ));
                }
                parts.push((line, take.quantity_e4));
            }
        }
        _ => return Err("EST_PROGRESS_HOW: choose a percentage of the estimate or quantities by line, not both".into()),
    }
    if parts.is_empty() {
        return Err("EST_PROGRESS_NOTHING: nothing is left to invoice on this estimate".into());
    }
    // A quantity so small its amount rounds to nothing can't be an invoice line.
    let mut billed: Vec<(i64, i64, i64)> = Vec::with_capacity(parts.len());
    for (line, quantity) in &parts {
        let amount = quantity_amount(*quantity, line.4).ok_or_else(overflow)?;
        if amount <= 0 {
            return Err(format!("EST_PROGRESS_TOO_SMALL: line {} ({}) would bill 0.00 at that quantity", line.1, line.2));
        }
        billed.push((line.0, *quantity, amount));
    }

    let (customer_name, tax_rate_id): (String, Option<i64>) =
        sqlx::query_as("SELECT c.name, e.tax_rate_id FROM estimates e JOIN customers c ON c.id = e.customer_id WHERE e.id = ?1")
            .bind(estimate_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(db_err)?;
    let invoice = InvoiceInput {
        invoice_number: None,
        customer_name,
        issue_date: input.issue_date,
        due_date: input.due_date,
        lines: parts
            .iter()
            .map(|(line, quantity)| InvoiceLineInput {
                description: line.2.clone(),
                quantity_e4: *quantity,
                rate_cents: Cents(line.4),
                income_account_id: line.6,
                product_service_id: line.7,
                class_id: line.8,
                is_taxable: line.9,
                service_date: None,
            })
            .collect(),
        currency: None,
        tax_rate_id,
        discount_cents: Cents::ZERO,
        details: Default::default(),
    };
    Ok((invoice, billed))
}

async fn link(tx: &mut Transaction<'_, Sqlite>, line_id: i64, invoice_id: i64, quantity_e4: i64, amount_cents: i64) -> Result<(), String> {
    sqlx::query("INSERT INTO estimate_progress (estimate_line_id, invoice_id, quantity_e4, amount_cents) VALUES (?1, ?2, ?3, ?4)")
        .bind(line_id)
        .bind(invoice_id)
        .bind(quantity_e4)
        .bind(amount_cents)
        .execute(&mut **tx)
        .await
        .map(|_| ())
        .map_err(db_err)
}

/// A quantity for a message: `0.3`, `2`, `1.25`.
fn quantity_text(quantity_e4: i64) -> String {
    let (whole, fraction) = (quantity_e4 / QUANTITY_SCALE, quantity_e4 % QUANTITY_SCALE);
    if fraction == 0 {
        whole.to_string()
    } else {
        format!("{whole}.{fraction:04}").trim_end_matches('0').to_string()
    }
}

/// An edited invoice is voided and written again. The replacement keeps its place as a progress
/// invoice for each estimate line it still bills: a line with the same item, description and rate,
/// for that line's quantity (capped at what the estimate line has left). A line changed beyond
/// that goes back to the estimate. Nothing is kept if the customer changed.
pub(crate) async fn follow_replaced_invoice(tx: &mut Transaction<'_, Sqlite>, old_invoice: i64, new_invoice: i64) -> Result<(), String> {
    type Old = (i64, String, i64, Option<i64>, i64, i64);
    let old: Vec<Old> = sqlx::query_as(
        "SELECT l.id, l.description, l.rate_cents, l.product_service_id, l.quantity_e4,
                COALESCE((SELECT SUM(p2.quantity_e4) FROM estimate_progress p2 JOIN invoices i ON i.id = p2.invoice_id WHERE p2.estimate_line_id = l.id AND i.is_voided = 0), 0)
         FROM estimate_progress p
         JOIN estimate_lines l ON l.id = p.estimate_line_id
         JOIN estimates e ON e.id = l.estimate_id
         JOIN invoices n ON n.id = ?2
         WHERE p.invoice_id = ?1 AND n.customer_id = e.customer_id AND e.status IN ('PENDING', 'ACCEPTED')
         ORDER BY l.line_number",
    )
    .bind(old_invoice)
    .bind(new_invoice)
    .fetch_all(&mut **tx)
    .await
    .map_err(db_err)?;
    if old.is_empty() {
        return Ok(());
    }
    let mut new_lines: Vec<(String, i64, Option<i64>, i64, i64)> = sqlx::query_as(
        "SELECT description, rate_cents, product_service_id, quantity_e4, amount_cents FROM invoice_items WHERE invoice_id = ?1 ORDER BY line_number",
    )
    .bind(new_invoice)
    .fetch_all(&mut **tx)
    .await
    .map_err(db_err)?;
    for (line_id, description, rate, product, quantity, taken) in old {
        let Some(at) = new_lines.iter().position(|n| n.0 == description && n.1 == rate && n.2 == product) else { continue };
        let (_, _, _, new_quantity, new_amount) = new_lines.remove(at);
        let take = new_quantity.min(quantity - taken);
        if take <= 0 {
            continue;
        }
        let amount = if take == new_quantity { new_amount } else { quantity_amount(take, rate).ok_or_else(overflow)? };
        if amount > 0 {
            link(tx, line_id, new_invoice, take, amount).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
