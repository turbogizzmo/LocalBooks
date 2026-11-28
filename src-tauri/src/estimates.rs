//! Estimates: non-posting quotes. Converting an accepted estimate creates and posts the invoice and
//! closes the estimate in one transaction.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::invoices::{validate_line, InvoiceInput, InvoiceLineInput};
use crate::ledger::{db_err, format_cents, rollback, MAX_LINE_CENTS};
use crate::money::Cents;
use crate::sales::{find_or_create_named, Party, SalesLineInput};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EstimateInput {
    pub customer_name: String,
    /// The number typed in the form's number box; `None` takes the next one (`doc_numbers`).
    #[serde(default)]
    pub estimate_number: Option<i64>,
    pub estimate_date: NaiveDate,
    pub expiration_date: Option<NaiveDate>,
    pub memo: Option<String>,
    pub lines: Vec<SalesLineInput>,
    #[serde(default)]
    pub tax_rate_id: Option<i64>,
    #[serde(default)]
    pub discount_cents: Cents,
    #[serde(flatten)]
    pub details: crate::sales_lists::SalesDetails,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct EstimateSummary {
    pub id: i64,
    pub estimate_number: i64,
    pub customer_name: String,
    pub estimate_date: String,
    pub expiration_date: Option<String>,
    pub status: String,
    pub memo: Option<String>,
    pub total_cents: Cents,
    pub tax_rate_id: Option<i64>,
    pub tax_cents: Cents,
    pub discount_cents: Cents,
    /// The invoice this estimate became (kept as a permanent link).
    pub converted_to_invoice_id: Option<i64>,
    pub invoice_number: Option<i64>,
    pub line_count: i64,
    /// The sales order this estimate became, if it did.
    pub sales_order_number: Option<i64>,
    /// Invoiced in parts (`progress_invoicing`): `NONE`, `PARTLY` or `FULLY`.
    pub progress: String,
}

const SUMMARY_SELECT: &str = "
    SELECT e.id, e.estimate_number, c.name AS customer_name, e.estimate_date, e.expiration_date, e.status, e.memo,
           e.total_cents, e.tax_rate_id, e.tax_cents, e.discount_cents, e.converted_to_invoice_id, i.invoice_number,
           (SELECT COUNT(*) FROM estimate_lines WHERE estimate_id = e.id) AS line_count,
           (SELECT o.order_number FROM sales_orders o WHERE o.estimate_id = e.id) AS sales_order_number,
           {PROGRESS} AS progress
    FROM estimates e
    JOIN customers c ON c.id = e.customer_id
    LEFT JOIN invoices i ON i.id = e.converted_to_invoice_id";

fn summary_select() -> String {
    SUMMARY_SELECT.replace("{PROGRESS}", crate::progress_invoicing::STATE_SQL)
}

pub async fn list_estimates(pool: &SqlitePool) -> Result<Vec<EstimateSummary>, String> {
    sqlx::query_as::<_, EstimateSummary>(sqlx::AssertSqlSafe(format!("{} ORDER BY e.estimate_number DESC", summary_select())))
        .fetch_all(pool)
        .await
        .map_err(db_err)
}

async fn get_estimate(pool: &SqlitePool, id: i64) -> Result<EstimateSummary, String> {
    sqlx::query_as::<_, EstimateSummary>(sqlx::AssertSqlSafe(format!("{} WHERE e.id = ?1", summary_select()))).bind(id).fetch_one(pool).await.map_err(db_err)
}

pub async fn create_estimate(pool: &SqlitePool, input: EstimateInput) -> Result<EstimateSummary, String> {
    let mut tx = crate::ledger::begin_write(pool).await.map_err(db_err)?;
    let id = match write_estimate(&mut tx, &input).await {
        Ok(id) => id,
        Err(err) => return Err(rollback(tx, err).await),
    };
    crate::ledger::commit_write(tx).await.map_err(db_err)?;
    get_estimate(pool, id).await
}

async fn write_estimate(tx: &mut Transaction<'_, Sqlite>, input: &EstimateInput) -> Result<i64, String> {
    if input.lines.is_empty() {
        return Err("EST_NO_ITEMS: an estimate requires at least one line".into());
    }
    if input.expiration_date.is_some_and(|exp| exp < input.estimate_date) {
        return Err("EST_EXPIRES_BEFORE_DATE: expiration date cannot be before the estimate date".into());
    }
    let mut total: i64 = 0;
    let mut amounts = Vec::with_capacity(input.lines.len());
    for (idx, line) in input.lines.iter().enumerate() {
        // A line may be priced at nothing (an included extra); the estimate as a whole may not.
        let amount = match line.rate_cents.get() {
            0 if (1..=crate::invoices::MAX_QUANTITY_E4).contains(&line.quantity_e4) => 0,
            _ => validate_line(line.quantity_e4, line.rate_cents.get(), idx + 1, "EST")?,
        };
        total = total
            .checked_add(amount)
            .filter(|t| *t <= MAX_LINE_CENTS)
            .ok_or_else(|| format!("EST_AMOUNT_TOO_LARGE: estimate total exceeds {}", format_cents(MAX_LINE_CENTS)))?;
        amounts.push(amount);
    }
    let form = &input.details.form_lines;
    let laid: Vec<crate::item_types::ItemAmount> =
        input.lines.iter().zip(&amounts).map(|(l, a)| crate::item_types::ItemAmount { amount_cents: *a, is_taxable: l.is_taxable }).collect();
    let layout = crate::item_types::lay_out(&laid, form, "EST")?;
    crate::item_types::check_form_lines(tx, form, &layout, "EST").await?;
    let numbers = layout.item_numbers();
    let total = layout.lines_cents;
    if input.discount_cents.is_negative() || input.discount_cents > Cents(total) {
        return Err("EST_BAD_DISCOUNT: a discount is between zero and the subtotal".into());
    }
    let taxable = layout.taxable_cents;
    let taxable = crate::sales_tax::taxable_after_discount(taxable, input.discount_cents.get(), total);
    let tax = crate::sales_tax::document_tax(tx, input.tax_rate_id, taxable, "EST").await?;
    let tax_cents = tax.as_ref().map_or(0, |t| t.cents);
    let total = Cents(total)
        .checked_sub(input.discount_cents)
        .and_then(|t| t.checked_add(Cents(tax_cents)))
        .map(Cents::get)
        .filter(|t| *t > 0 && *t <= MAX_LINE_CENTS)
        .ok_or("EST_AMOUNT_TOO_LARGE: the estimate total must be above zero and in range")?;
    let customer_id = find_or_create_named(tx, Party::Customer, &input.customer_name).await?;

    let number = crate::doc_numbers::take_number(tx, crate::doc_numbers::DocKind::Estimate, input.estimate_number).await?;
    let estimate_id: i64 = sqlx::query_scalar(
        "INSERT INTO estimates (estimate_number, customer_id, estimate_date, expiration_date, memo, total_cents, tax_rate_id, tax_cents, discount_cents)
         VALUES (?9, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) RETURNING id",
    )
    .bind(customer_id)
    .bind(input.estimate_date)
    .bind(input.expiration_date)
    .bind(input.memo.as_deref().map(str::trim).filter(|m| !m.is_empty()))
    .bind(total)
    .bind(tax.as_ref().and_then(|t| t.rate_id))
    .bind(tax_cents)
    .bind(input.discount_cents)
    .bind(number)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_err)?;

    for (idx, (line, amount)) in input.lines.iter().zip(amounts).enumerate() {
        let classification: Option<String> =
            sqlx::query_scalar("SELECT t.classification FROM chart_of_accounts a JOIN account_types t ON t.code = a.account_type WHERE a.id = ?1")
                .bind(line.income_account_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(db_err)?;
        if classification.as_deref() != Some("INCOME") {
            return Err(format!("EST_NOT_INCOME_ACCOUNT: line {} must use an Income account", idx + 1));
        }
        if let Some(class) = line.class_id {
            crate::classes::check_usable(tx, class, &format!("EST: line {}", idx + 1)).await?;
        }
        sqlx::query(
            "INSERT INTO estimate_lines
                (estimate_id, line_number, product_service_id, description, quantity_e4, rate_cents, amount_cents, income_account_id, class_id, is_taxable)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .bind(estimate_id)
        .bind(numbers[idx])
        .bind(line.product_service_id)
        .bind(line.description.trim())
        .bind(line.quantity_e4)
        .bind(line.rate_cents)
        .bind(amount)
        .bind(line.income_account_id)
        .bind(line.class_id)
        .bind(line.is_taxable && tax.is_some())
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    }
    crate::item_types::write_charges(tx, crate::sales_lists::SalesDoc::Estimate, estimate_id, &crate::item_types::charge_rows(form, &layout), tax.is_some())
        .await?;
    crate::item_types::write_form_lines(tx, crate::sales_lists::SalesDoc::Estimate, estimate_id, form, &layout, tax.is_some()).await?;
    crate::sales_lists::write_details(tx, crate::sales_lists::SalesDoc::Estimate, estimate_id, &input.details).await?;
    Ok(estimate_id)
}

/// Marks an open estimate ACCEPTED, REJECTED or back to PENDING.
pub async fn set_estimate_status(pool: &SqlitePool, estimate_id: i64, status: &str) -> Result<EstimateSummary, String> {
    if !matches!(status, "PENDING" | "ACCEPTED" | "REJECTED") {
        return Err(format!("EST_BAD_STATUS: '{status}' is not a status you can set; convert to invoice to close"));
    }
    // An estimate that became a sales order goes on through the order; its status stays.
    let ordered: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM sales_orders WHERE estimate_id = ?1)").bind(estimate_id).fetch_one(pool).await.map_err(db_err)?;
    if ordered {
        return Err("EST_ORDERED: this estimate became a sales order; its status no longer changes".into());
    }
    if status == "REJECTED" {
        let mut tx = pool.begin().await.map_err(db_err)?;
        if crate::progress_invoicing::has_live(&mut tx, estimate_id).await? {
            return Err("EST_PROGRESS: this estimate is being invoiced in parts and can't be rejected; void its progress invoices first".into());
        }
    }
    let result = sqlx::query("UPDATE estimates SET status = ?1 WHERE id = ?2 AND status <> 'CONVERTED'")
        .bind(status)
        .bind(estimate_id)
        .execute(pool)
        .await
        .map_err(db_err)?;
    if result.rows_affected() != 1 {
        return Err("EST_CONVERTED: this estimate is already converted or does not exist".into());
    }
    get_estimate(pool, estimate_id).await
}

/// Creates and posts an invoice from the estimate's lines and closes the estimate, atomically.
pub async fn convert_to_invoice(pool: &SqlitePool, estimate_id: i64, issue_date: NaiveDate, due_date: NaiveDate) -> Result<EstimateSummary, String> {
    // Zero-amount lines (headings, optional extras priced at nothing) can stay off the invoice.
    let drop_zero = crate::sales_prefs::drop_zero_lines(pool).await?;
    let mut tx = crate::ledger::begin_write(pool).await.map_err(db_err)?;
    let result = async {
        let customer_name = check_convertible(&mut tx, estimate_id).await?;
        let carried = crate::sales_lists::details_in_tx(&mut tx, crate::sales_lists::SalesDoc::Estimate, estimate_id).await?;
        let (tax_rate_id, discount_cents): (Option<i64>, i64) =
            sqlx::query_as("SELECT tax_rate_id, discount_cents FROM estimates WHERE id = ?1").bind(estimate_id).fetch_one(&mut *tx).await.map_err(db_err)?;
        type Row = (String, i64, i64, i64, Option<i64>, Option<i64>, bool, i64, Option<i64>, i64);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT description, quantity_e4, rate_cents, income_account_id, product_service_id, class_id, is_taxable, line_number, percent_ppm, amount_cents
             FROM estimate_lines WHERE estimate_id = ?1 ORDER BY line_number",
        )
        .bind(estimate_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_err)?;
        // Subtotals, discounts and percent charges come over in their places; a percent charge is
        // worked out again on the invoice.
        let (charges, lines): (Vec<Row>, Vec<Row>) = rows.into_iter().partition(|r| r.8.is_some());
        let numbers: Vec<i64> = lines.iter().map(|l| l.7).collect();
        let stored = crate::item_types::form_lines_of(&mut *tx, crate::sales_lists::SalesDoc::Estimate, estimate_id).await?;
        let mut placed: Vec<(i64, crate::item_types::FormLineInput)> =
            stored.iter().map(|v| v.line_number).zip(crate::item_types::inputs_of(&stored, &numbers)).collect();
        placed.extend(charges.iter().map(|c| (c.7, crate::item_types::charge_input(c.7, &c.0, c.8.unwrap_or(0), c.3, c.4, c.5, c.6, &numbers))));
        placed.sort_by_key(|(n, _)| *n);
        let form = placed.into_iter().map(|(_, f)| f).collect();
        // Zero-amount lines the company leaves off; the form lines keep their places among the rest.
        let kept = crate::item_types::kept_lines(&lines.iter().map(|l| l.9).collect::<Vec<_>>(), drop_zero);
        let form = crate::item_types::without_items(form, &kept);
        let lines: Vec<Row> = lines.into_iter().zip(&kept).filter(|(_, k)| **k).map(|(l, _)| l).collect();
        if let Some(n) = lines.iter().position(|l| l.9 == 0) {
            return Err(format!(
                "EST_ZERO_LINE: line {} has no amount, and an invoice line needs one. Open the estimate in Create Invoices to price it, or turn on leaving zero-amount lines off in Preferences › Sales & Customers",
                n + 1
            ));
        }
        let mut details = carried.clone();
        details.form_lines = form;
        let invoice = InvoiceInput {
            invoice_number: None,
            customer_name,
            issue_date,
            due_date,
            lines: lines
                .into_iter()
                .map(|(description, quantity_e4, rate_cents, income_account_id, product_service_id, class_id, is_taxable, _, _, _)| InvoiceLineInput {
                    description,
                    quantity_e4,
                    rate_cents: Cents(rate_cents),
                    income_account_id,
                    product_service_id,
                    class_id,
                    is_taxable, service_date: None,
                })
                .collect(),
            currency: None,
            tax_rate_id,
            discount_cents: Cents(discount_cents),
            details,
        };
        // The estimate's rep, shipping and printed fields carry over to its invoice as they are.
        let invoice_id = crate::invoices::write_invoice_carrying(&mut tx, &invoice, &carried).await?;
        sqlx::query("UPDATE estimates SET status = 'CONVERTED', converted_to_invoice_id = ?1 WHERE id = ?2")
            .bind(invoice_id)
            .bind(estimate_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        Ok(())
    }
    .await;
    match result {
        Ok(()) => {
            crate::ledger::commit_write(tx).await.map_err(db_err)?;
            get_estimate(pool, estimate_id).await
        }
        Err(err) => Err(rollback(tx, err).await),
    }
}

/// One estimate line, for loading an estimate into the invoice form.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct EstimateLineView {
    pub line_number: i64,
    /// Set on a percent charge: its percent of the line above.
    pub percent_ppm: Option<i64>,
    pub product_service_id: Option<i64>,
    pub description: String,
    pub quantity_e4: i64,
    pub rate_cents: Cents,
    pub income_account_id: i64,
    pub class_id: Option<i64>,
    pub is_taxable: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EstimateDetail {
    pub estimate: EstimateSummary,
    pub lines: Vec<EstimateLineView>,
    pub details: crate::sales_lists::SalesDetailsView,
    /// Subtotals and other non-item lines, numbered with `lines`.
    pub form_lines: Vec<crate::item_types::FormLineView>,
}

pub async fn estimate_detail(pool: &SqlitePool, estimate_id: i64) -> Result<EstimateDetail, String> {
    let estimate = get_estimate(pool, estimate_id).await?;
    let lines = sqlx::query_as(
        "SELECT line_number, percent_ppm, product_service_id, description, quantity_e4, rate_cents, income_account_id, class_id, is_taxable
         FROM estimate_lines WHERE estimate_id = ?1 ORDER BY line_number",
    )
    .bind(estimate_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let details = crate::sales_lists::document_details(pool, crate::sales_lists::SalesDoc::Estimate, estimate_id).await?;
    let form_lines = crate::item_types::form_lines_of(pool, crate::sales_lists::SalesDoc::Estimate, estimate_id).await?;
    Ok(EstimateDetail { estimate, lines, details, form_lines })
}

/// Refuses converting an estimate that is already invoiced or was rejected.
async fn check_convertible(tx: &mut Transaction<'_, Sqlite>, estimate_id: i64) -> Result<String, String> {
    let header: Option<(String, String)> = sqlx::query_as("SELECT c.name, e.status FROM estimates e JOIN customers c ON c.id = e.customer_id WHERE e.id = ?1")
        .bind(estimate_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(db_err)?;
    let (customer_name, status) = header.ok_or_else(|| format!("EST_NOT_FOUND: estimate {estimate_id} does not exist"))?;
    let ordered: Option<i64> =
        sqlx::query_scalar("SELECT order_number FROM sales_orders WHERE estimate_id = ?1").bind(estimate_id).fetch_optional(&mut **tx).await.map_err(db_err)?;
    if let Some(number) = ordered {
        return Err(format!("EST_ORDERED: this estimate became sales order #{number}; invoice the order instead"));
    }
    if crate::progress_invoicing::has_live(tx, estimate_id).await? {
        return Err("EST_PROGRESS: this estimate is being invoiced in parts; invoice the rest with a progress invoice".into());
    }
    match status.as_str() {
        "CONVERTED" => Err("EST_CONVERTED: this estimate has already been converted to an invoice".to_string()),
        "REJECTED" => Err("EST_REJECTED: a rejected estimate cannot be invoiced; mark it pending or accepted first".to_string()),
        _ => Ok(customer_name),
    }
}

/// Posts an invoice that was started from an estimate (and possibly edited in the invoice form), and
/// marks the estimate converted, in one transaction: the estimate is never marked converted for an
/// invoice that did not post.
pub async fn invoice_from_estimate(pool: &SqlitePool, estimate_id: i64, mut input: InvoiceInput) -> Result<crate::invoices::InvoiceSummary, String> {
    let drop_zero = crate::sales_prefs::drop_zero_lines(pool).await?;
    // Zero-amount lines the company leaves off; subtotals and the other form lines keep their places.
    let amounts: Vec<i64> = input.lines.iter().map(|l| crate::ledger::quantity_amount(l.quantity_e4, l.rate_cents.get()).unwrap_or(1)).collect();
    let kept = crate::item_types::kept_lines(&amounts, drop_zero);
    input.details.form_lines = crate::item_types::without_items(std::mem::take(&mut input.details.form_lines), &kept);
    let lines = std::mem::take(&mut input.lines);
    input.lines = lines.into_iter().zip(&kept).filter(|(_, k)| **k).map(|(l, _)| l).collect();
    let mut tx = crate::ledger::begin_write(pool).await.map_err(db_err)?;
    let result = async {
        check_convertible(&mut tx, estimate_id).await?;
        // Details the form kept from the estimate come over even if they would not be offered now.
        let carried = crate::sales_lists::details_in_tx(&mut tx, crate::sales_lists::SalesDoc::Estimate, estimate_id).await?;
        let invoice_id = crate::invoices::write_invoice_carrying(&mut tx, &input, &carried).await?;
        sqlx::query("UPDATE estimates SET status = 'CONVERTED', converted_to_invoice_id = ?1 WHERE id = ?2")
            .bind(invoice_id)
            .bind(estimate_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        Ok(invoice_id)
    }
    .await;
    match result {
        Ok(invoice_id) => {
            crate::ledger::commit_write(tx).await.map_err(db_err)?;
            crate::invoices::get_summary(pool, invoice_id).await
        }
        Err(err) => Err(rollback(tx, err).await),
    }
}

#[cfg(test)]
mod tests;
