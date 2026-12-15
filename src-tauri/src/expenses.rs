//! Expenses: vendors, bills (accrual: Dr each split account / Cr Accounts Payable), bill payments
//! (Dr Accounts Payable / Cr bank or credit card), and expenses & checks (cash basis: Dr each split
//! account / Cr the bank or credit card), and credit card credits (the reverse of a card charge: Dr the
//! card / Cr each split account). Bills support partial payments like invoices.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::ledger::{convert_lines, db_err, format_cents, post_entry_in_tx, rollback, EntrySource, ForeignCurrency, JournalEntry, JournalLine, MAX_LINE_CENTS};
use crate::money::Cents;
use crate::sales::{create_party, find_or_create_named, Party, PartyView};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillLineInput {
    pub account_id: i64,
    pub amount_cents: Cents,
    pub memo: Option<String>,
    /// Optional item pricing: quantity scaled by 10,000 and unit rate. When given, the line amount
    /// must equal round_half_up(quantity_e4 × rate_cents / 10,000).
    #[serde(default)]
    pub quantity_e4: Option<i64>,
    #[serde(default)]
    pub rate_cents: Option<Cents>,
    /// The product bought. A tracked inventory product adds the quantity to stock at this line's
    /// cost; the line must then post to that product's inventory account and give a quantity.
    #[serde(default)]
    pub product_service_id: Option<i64>,
    #[serde(default)]
    pub class_id: Option<i64>,
    /// The customer or job this cost is for (job costing); it doesn't change how the line posts.
    #[serde(default)]
    pub customer_id: Option<i64>,
    /// Whether to invoice this cost to its customer or job (Sales › Bill Costs). Without a
    /// customer a line is never billable; left out, it follows Preferences › Time & Expenses ›
    /// "Mark all expenses as billable".
    #[serde(default)]
    pub billable: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillInput {
    pub vendor_name: String,
    pub bill_number: Option<String>,
    pub bill_date: NaiveDate,
    pub due_date: NaiveDate,
    pub memo: Option<String>,
    /// The bill total as printed on the vendor's bill; the split lines must add up to it exactly.
    pub total_cents: Cents,
    pub lines: Vec<BillLineInput>,
    /// The vendor's term the bill was entered with (its due date is entered with it).
    #[serde(default)]
    pub terms_id: Option<i64>,
    /// Discount and charge lines among the split lines (`purchase_lines`).
    #[serde(default)]
    pub form_lines: Vec<crate::purchase_lines::PurchaseFormLineInput>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillPaymentInput {
    pub bill_id: i64,
    pub payment_account_id: i64,
    pub payment_date: NaiveDate,
    pub amount_cents: Cents,
    pub reference: Option<String>,
    /// Pay Bills' "Print later": the check waits in File › Print Forms › Checks and gets its number
    /// (`reference`, which must be empty) when it prints.
    #[serde(default)]
    pub to_be_printed: bool,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct BillSummary {
    pub id: i64,
    pub vendor_id: i64,
    pub vendor_name: String,
    pub bill_number: Option<String>,
    pub bill_date: String,
    pub due_date: String,
    pub memo: Option<String>,
    pub total_cents: Cents,
    pub amount_paid_cents: Cents,
    pub balance_cents: Cents,
    pub status: String,
    pub journal_entry_id: Option<i64>,
    pub last_payment_date: Option<String>,
    pub line_count: i64,
    /// The category when every line uses the same one.
    pub category_account_id: Option<i64>,
    pub first_description: Option<String>,
    pub is_voided: bool,
    /// The term it was entered with, and the early-payment discount that term offers.
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub terms: crate::profile_lists::DocumentTerms,
}

fn with_discount(mut bill: BillSummary) -> BillSummary {
    bill.terms.fill(bill.total_cents.get());
    bill
}

const BILL_SELECT: &str = "
    SELECT b.id, b.vendor_id, v.name AS vendor_name, b.bill_number, b.bill_date, b.due_date, b.memo,
           b.total_cents, b.amount_paid_cents, b.total_cents - b.amount_paid_cents AS balance_cents, b.status,
           b.journal_entry_id,
           (SELECT MAX(payment_date) FROM bill_payments WHERE bill_id = b.id AND is_voided = 0) AS last_payment_date,
           (SELECT COUNT(*) FROM bill_lines WHERE bill_id = b.id) AS line_count,
           (SELECT CASE WHEN COUNT(DISTINCT account_id) = 1 THEN MAX(account_id) END
            FROM bill_lines WHERE bill_id = b.id) AS category_account_id,
           (SELECT NULLIF(memo, '') FROM bill_lines WHERE bill_id = b.id ORDER BY line_number LIMIT 1) AS first_description,
           b.is_voided,
           tm.id AS terms_id, tm.name AS terms_name, COALESCE(tm.discount_ppm, 0) AS discount_ppm,
           CASE WHEN tm.discount_days IS NOT NULL THEN date(b.bill_date, '+' || tm.discount_days || ' days') END AS discount_until
    FROM bills b JOIN vendors v ON v.id = b.vendor_id LEFT JOIN terms tm ON tm.id = b.terms_id";

fn clean(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|s| !s.is_empty())
}

pub async fn list_vendors(pool: &SqlitePool) -> Result<Vec<PartyView>, String> {
    sqlx::query_as::<_, PartyView>(
        "SELECT v.id, v.name, v.email, v.is_active, v.terms_days, v.terms_id,
                COALESCE((SELECT SUM(total_cents - amount_paid_cents) FROM bills
                          WHERE vendor_id = v.id AND status IN ('UNPAID', 'PARTIAL') AND is_voided = 0), 0)
                - COALESCE((SELECT SUM(remaining_cents) FROM v_vendor_credit_balances WHERE vendor_id = v.id), 0) AS open_balance_cents
         FROM vendors v ORDER BY v.name COLLATE NOCASE",
    )
    .fetch_all(pool)
    .await
    .map_err(db_err)
}

pub async fn create_vendor(pool: &SqlitePool, name: &str, email: Option<&str>) -> Result<PartyView, String> {
    let id = create_party(pool, Party::Vendor, name, email).await?;
    list_vendors(pool).await?.into_iter().find(|v| v.id == id).ok_or_else(|| "PARTY_NOT_FOUND: vendor was not saved".into())
}

pub async fn list_bills(pool: &SqlitePool) -> Result<Vec<BillSummary>, String> {
    sqlx::query_as::<_, BillSummary>(sqlx::AssertSqlSafe(format!(
        "{BILL_SELECT} ORDER BY b.is_voided, CASE b.status WHEN 'PAID' THEN 1 ELSE 0 END, b.due_date, b.id"
    )))
    .fetch_all(pool)
    .await
    .map(|all| all.into_iter().map(with_discount).collect())
    .map_err(db_err)
}

async fn get_bill(pool: &SqlitePool, bill_id: i64) -> Result<BillSummary, String> {
    sqlx::query_as::<_, BillSummary>(sqlx::AssertSqlSafe(format!("{BILL_SELECT} WHERE b.id = ?1")))
        .bind(bill_id)
        .fetch_one(pool)
        .await
        .map(with_discount)
        .map_err(db_err)
}

/// Pure validation; returns the bill total.
pub fn validate_bill(input: &BillInput) -> Result<i64, String> {
    if input.vendor_name.trim().is_empty() {
        return Err("BILL_NO_VENDOR: enter a vendor".into());
    }
    if input.due_date < input.bill_date {
        return Err("BILL_DUE_BEFORE_DATE: due date cannot be earlier than the bill date".into());
    }
    if input.lines.is_empty() {
        return Err("BILL_NO_ITEMS: a bill requires at least one line".into());
    }
    for (idx, line) in input.lines.iter().enumerate() {
        match (line.quantity_e4, line.rate_cents) {
            (None, None) => {}
            (Some(q), Some(r)) => {
                let priced = crate::invoices::validate_line(q, r.get(), idx + 1, "BILL")?;
                if priced != line.amount_cents.get() {
                    return Err(format!(
                        "BILL_LINE_MISMATCH: split line {} quantity × rate is {}, not {}",
                        idx + 1,
                        format_cents(priced),
                        format_cents(line.amount_cents.get())
                    ));
                }
            }
            _ => return Err(format!("BILL_LINE_INCOMPLETE: split line {} needs both a quantity and a rate, or neither", idx + 1)),
        }
    }
    sum_split_lines(input.lines.iter().map(|l| l.amount_cents.get()), "BILL")?;
    let splits: Vec<i64> = input.lines.iter().map(|l| l.amount_cents.get()).collect();
    let (_, total) = crate::purchase_lines::lay_out(&splits, &input.form_lines, "BILL")?;
    if total != input.total_cents.get() {
        let unallocated = input.total_cents.checked_sub(Cents(total)).ok_or("BILL_AMOUNT_TOO_LARGE: the bill total is out of range")?;
        return Err(format!(
            "BILL_SPLIT_MISMATCH: split lines, discounts and charges add up to {} but the bill total is {} ({} unallocated)",
            format_cents(total),
            format_cents(input.total_cents.get()),
            format_cents(unallocated.get())
        ));
    }
    Ok(total)
}

/// Sums split-line amounts, rejecting non-positive lines and overflow. `code` prefixes the errors.
fn sum_split_lines(amounts: impl Iterator<Item = i64>, code: &str) -> Result<i64, String> {
    let mut total: i64 = 0;
    for (idx, amount) in amounts.enumerate() {
        if !(1..=MAX_LINE_CENTS).contains(&amount) {
            return Err(format!("{code}_BAD_AMOUNT: split line {} amount must be greater than zero", idx + 1));
        }
        total = total
            .checked_add(amount)
            .filter(|t| *t <= MAX_LINE_CENTS)
            .ok_or_else(|| format!("{code}_AMOUNT_TOO_LARGE: total exceeds {}", format_cents(MAX_LINE_CENTS)))?;
    }
    Ok(total)
}

/// Records a vendor bill: Dr each expense category / Cr Accounts Payable, atomically.
pub async fn post_vendor_bill(pool: &SqlitePool, input: BillInput) -> Result<BillSummary, String> {
    let mut tx = crate::ledger::begin_write(pool).await.map_err(db_err)?;
    let bill_id = match write_bill(&mut tx, &input).await {
        Ok(id) => id,
        Err(err) => return Err(rollback(tx, err).await),
    };
    crate::ledger::commit_write(tx).await.map_err(db_err)?;
    get_bill(pool, bill_id).await
}

/// Whether a line is billable: only with a customer or job, and by the company default when the
/// form didn't say. The default marks only a line on an expense account (`account_id`): that is
/// the cost billing can charge on, while a stock item or an asset bought for a job is job-costed
/// but not billed at cost.
pub(crate) async fn is_billable(
    tx: &mut Transaction<'_, Sqlite>,
    billable: Option<bool>,
    customer_id: Option<i64>,
    account_id: Option<i64>,
) -> Result<bool, String> {
    if customer_id.is_none() {
        return Ok(false);
    }
    match billable {
        Some(b) => Ok(b),
        None => {
            let class: Option<String> = sqlx::query_scalar("SELECT classification FROM v_chart_of_accounts WHERE id = ?1")
                .bind(account_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(db_err)?;
            if class.as_deref() != Some("EXPENSE") {
                return Ok(false);
            }
            let key = crate::preferences::tax_time::EXPENSES_BILLABLE;
            let saved: Option<String> =
                sqlx::query_scalar("SELECT value FROM system_preferences WHERE key = ?1").bind(key).fetch_optional(&mut **tx).await.map_err(db_err)?;
            // On unless turned off: the default in `preferences::DEFAULTS`.
            Ok(saved.as_deref() != Some("false"))
        }
    }
}

/// The memo a check takes when it has none: the vendor's account number, by preference
/// (Preferences › Checking).
async fn check_memo(tx: &mut Transaction<'_, Sqlite>, vendor_id: Option<i64>) -> Result<Option<String>, String> {
    let Some(vendor) = vendor_id else { return Ok(None) };
    let key = crate::preferences::tax_time::CHECK_MEMO_ACCOUNT;
    let on: Option<String> =
        sqlx::query_scalar("SELECT value FROM system_preferences WHERE key = ?1").bind(key).fetch_optional(&mut **tx).await.map_err(db_err)?;
    if on.as_deref() != Some("true") {
        return Ok(None);
    }
    let number: Option<String> =
        sqlx::query_scalar("SELECT NULLIF(trim(account_number), '') FROM vendors WHERE id = ?1").bind(vendor).fetch_one(&mut **tx).await.map_err(db_err)?;
    Ok(number.map(|n| format!("Acct #{n}")))
}

/// The account number a vendor knows this company by (printed in check memos by preference).
pub async fn vendor_account_number(pool: &SqlitePool, vendor_id: i64) -> Result<Option<String>, String> {
    sqlx::query_scalar::<_, Option<String>>("SELECT account_number FROM vendors WHERE id = ?1")
        .bind(vendor_id)
        .fetch_optional(pool)
        .await
        .map_err(db_err)?
        .ok_or_else(|| "PARTY_NOT_FOUND: that vendor does not exist".to_string())
}

/// Saves a vendor's account number (blank clears it); returns what was stored.
pub async fn set_vendor_account_number(pool: &SqlitePool, vendor_id: i64, number: Option<&str>) -> Result<Option<String>, String> {
    let number = number.map(str::trim).filter(|n| !n.is_empty());
    if number.is_some_and(|n| n.chars().count() > 40) {
        return Err("PARTY_BAD_ACCOUNT_NUMBER: an account number is at most 40 characters".into());
    }
    let done = sqlx::query("UPDATE vendors SET account_number = ?1 WHERE id = ?2").bind(number).bind(vendor_id).execute(pool).await.map_err(db_err)?;
    if done.rows_affected() == 0 {
        return Err("PARTY_NOT_FOUND: that vendor does not exist".into());
    }
    Ok(number.map(str::to_string))
}

pub(crate) async fn write_bill(tx: &mut Transaction<'_, Sqlite>, input: &BillInput) -> Result<i64, String> {
    write_bill_carrying(tx, input, None).await
}

/// Like [`write_bill`], for a bill that replaces an edited one: its term (`carried_terms`) may be
/// kept even when it has since been made inactive.
pub(crate) async fn write_bill_carrying(tx: &mut Transaction<'_, Sqlite>, input: &BillInput, carried_terms: Option<i64>) -> Result<i64, String> {
    let total = validate_bill(input)?;
    let splits: Vec<i64> = input.lines.iter().map(|l| l.amount_cents.get()).collect();
    let (form_amounts, _) = crate::purchase_lines::lay_out(&splits, &input.form_lines, "BILL")?;
    crate::purchase_lines::check(tx, &input.form_lines, "BILL").await?;
    let vendor_name = input.vendor_name.trim();
    let vendor_id = find_or_create_named(tx, Party::Vendor, vendor_name).await?;
    if let Some(terms) = input.terms_id {
        crate::profile_lists::check_terms(tx, terms, carried_terms, "BILL").await?;
    }

    let bill_id: i64 = sqlx::query_scalar(
        "INSERT INTO bills (vendor_id, bill_number, bill_date, due_date, memo, total_cents, status, terms_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'DRAFT', ?7) RETURNING id",
    )
    .bind(vendor_id)
    .bind(clean(input.bill_number.as_deref()))
    .bind(input.bill_date)
    .bind(input.due_date)
    .bind(clean(input.memo.as_deref()))
    .bind(total)
    .bind(input.terms_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_err)?;

    let mut debits: Vec<((i64, Option<i64>), i64)> = Vec::new();
    let mut received: Vec<(i64, i64, i64)> = Vec::new(); // (item, quantity, cost)
    for (idx, line) in input.lines.iter().enumerate() {
        let n = idx + 1;
        if let Some(product) = line.product_service_id {
            if let Some(item) = crate::inventory::check_purchase_line(tx, product, line.account_id, line.quantity_e4, n).await? {
                received.push((item, line.quantity_e4.unwrap_or_default(), line.amount_cents.get()));
            }
        }
        let category: Option<(String, String, bool, bool)> = sqlx::query_as(
            "SELECT t.classification, a.account_type, a.is_active, a.is_system
             FROM chart_of_accounts a JOIN account_types t ON t.code = a.account_type WHERE a.id = ?1",
        )
        .bind(line.account_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(db_err)?;
        match category {
            None => return Err(format!("BILL_UNKNOWN_ACCOUNT: line {n} references an account that does not exist")),
            Some((_, _, false, _)) => return Err(format!("BILL_INACTIVE_ACCOUNT: line {n} uses an inactive account")),
            Some((class, kind, _, is_system))
                if is_system || !(class == "EXPENSE" || matches!(kind.as_str(), "FIXED_ASSET" | "OTHER_ASSET" | "OTHER_CURRENT_ASSET")) =>
            {
                return Err(format!("BILL_BAD_CATEGORY: line {n} must use an expense or asset category"))
            }
            Some(_) => {}
        }
        if let Some(class) = line.class_id {
            crate::classes::check_usable(tx, class, &format!("BILL: line {n}")).await?;
        }
        if let Some(job) = line.customer_id {
            crate::job_reports::check_job(tx, job, &format!("BILL: line {n}")).await?;
        }

        let billable = is_billable(tx, line.billable, line.customer_id, Some(line.account_id)).await?;
        sqlx::query(
            "INSERT INTO bill_lines (bill_id, line_number, memo, account_id, amount_cents, quantity_e4, rate_cents, product_service_id, class_id, customer_id, is_billable)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )
        .bind(bill_id)
        .bind(n as i64)
        .bind(clean(line.memo.as_deref()).unwrap_or(""))
        .bind(line.account_id)
        .bind(line.amount_cents)
        .bind(line.quantity_e4)
        .bind(line.rate_cents)
        .bind(line.product_service_id)
        .bind(line.class_id)
        .bind(line.customer_id)
        .bind(billable)
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
        // One debit per distinct account and class, in first-appearance order.
        let key = (line.account_id, line.class_id);
        match debits.iter_mut().find(|(k, _)| *k == key) {
            Some((_, sum)) => *sum = sum.checked_add(line.amount_cents.get()).ok_or("BILL_AMOUNT_TOO_LARGE: the bill is too large")?,
            None => debits.push((key, line.amount_cents.get())),
        }
    }

    let ap_account = system_account(tx, "ACCOUNTS_PAYABLE").await?;
    let mut lines: Vec<JournalLine> = debits.into_iter().map(|((account, class), cents)| JournalLine::debit(account, cents).with_class(class)).collect();
    lines.extend(crate::purchase_lines::journal_lines(&input.form_lines, &form_amounts, true));
    crate::purchase_lines::write(tx, crate::purchase_lines::PurchaseDoc::Bill, bill_id, &input.form_lines, &form_amounts).await?;
    lines.push(JournalLine::credit(ap_account, total));
    let receipt = crate::inventory::plan_receipt(tx, &received).await?;
    lines.extend(receipt.lines.iter().cloned());
    let reference = clean(input.bill_number.as_deref()).map(|n| format!(" #{n}")).unwrap_or_default();
    let entry = JournalEntry { id: None, date: input.bill_date, description: format!("Bill{reference} - {vendor_name}"), lines, currency: None };
    let entry_id = post_entry_in_tx(tx, &entry, EntrySource::Bill(bill_id)).await?;
    receipt.record(tx, input.bill_date, entry_id).await?;

    sqlx::query("UPDATE bills SET status = 'UNPAID', journal_entry_id = ?1 WHERE id = ?2")
        .bind(entry_id)
        .bind(bill_id)
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    Ok(bill_id)
}

/// Pays all or part of an open bill: Dr Accounts Payable / Cr the bank or credit card account.
pub async fn pay_vendor_bill(pool: &SqlitePool, input: BillPaymentInput) -> Result<BillSummary, String> {
    let bill_id = input.bill_id;
    pay_vendor_bills(pool, vec![input]).await?;
    get_bill(pool, bill_id).await
}

/// Pay Bills: pays several bills at once. Every payment posts, or none do.
pub async fn pay_vendor_bills(pool: &SqlitePool, inputs: Vec<BillPaymentInput>) -> Result<usize, String> {
    if inputs.is_empty() {
        return Err("BILL_NOTHING_TO_PAY: select at least one bill".into());
    }
    let mut tx = crate::ledger::begin_write(pool).await.map_err(db_err)?;
    let mut queued = Vec::new();
    for input in &inputs {
        match write_bill_payment(&mut tx, input, "STANDARD").await {
            Ok(id) if input.to_be_printed => queued.push(id),
            Ok(_) => {}
            Err(err) => return Err(rollback(tx, err).await),
        }
    }
    if let Err(err) = group_queued_checks(&mut tx, &queued).await {
        return Err(rollback(tx, err).await);
    }
    crate::ledger::commit_write(tx).await.map_err(db_err)?;
    Ok(inputs.len())
}

/// Puts the queued bill payments Pay Bills just wrote on one check per vendor and bank account:
/// each group shares the id of its first payment.
pub(crate) async fn group_queued_checks(tx: &mut Transaction<'_, Sqlite>, payment_ids: &[i64]) -> Result<(), String> {
    if payment_ids.is_empty() {
        return Ok(());
    }
    let ids = serde_json::to_string(payment_ids).map_err(|e| e.to_string())?;
    sqlx::query(
        "WITH mine AS (SELECT p.id, b.vendor_id, p.payment_account_id FROM bill_payments p JOIN bills b ON b.id = p.bill_id
                       WHERE p.id IN (SELECT value FROM json_each(?1)) AND p.to_be_printed = 1)
         UPDATE bill_payments SET check_group_id = (
             SELECT MIN(o.id) FROM mine m JOIN mine o ON o.vendor_id = m.vendor_id AND o.payment_account_id = m.payment_account_id
             WHERE m.id = bill_payments.id)
         WHERE id IN (SELECT id FROM mine)",
    )
    .bind(ids)
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct BillPaymentView {
    pub id: i64,
    pub payment_date: String,
    pub amount_cents: Cents,
    pub payment_account_id: i64,
    pub reference: Option<String>,
    pub journal_entry_id: Option<i64>,
    pub is_voided: bool,
    /// `STANDARD`, or `ACH` when paid by an ACH file.
    pub kind: String,
}

pub async fn list_bill_payments(pool: &SqlitePool, bill_id: i64) -> Result<Vec<BillPaymentView>, String> {
    sqlx::query_as::<_, BillPaymentView>(
        "SELECT id, payment_date, amount_cents, payment_account_id, reference, journal_entry_id, is_voided, kind
         FROM bill_payments WHERE bill_id = ?1 ORDER BY payment_date, id",
    )
    .bind(bill_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)
}

/// The next check number for a bank account: one more than the highest number used by its checks
/// or check bill payments (voided ones too, so a number is never used twice), or 1001 for the first.
pub async fn next_check_number(pool: &SqlitePool, account_id: i64) -> Result<String, String> {
    let used: Vec<String> = sqlx::query_scalar(
        "SELECT check_number FROM expenses WHERE payment_account_id = ?1 AND check_number IS NOT NULL
         UNION ALL
         SELECT reference FROM bill_payments WHERE payment_account_id = ?1 AND kind = 'STANDARD' AND reference IS NOT NULL",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let highest = used.iter().filter_map(|n| n.trim().parse::<u64>().ok()).max();
    Ok(highest.map_or_else(|| "1001".into(), |n| (n + 1).to_string()))
}

/// Records one bill payment of `kind` (`STANDARD`, or `ACH` from an ACH file) and posts it. Returns its id.
pub(crate) async fn write_bill_payment(tx: &mut Transaction<'_, Sqlite>, input: &BillPaymentInput, kind: &str) -> Result<i64, String> {
    let amount = input.amount_cents.get();
    if amount <= 0 {
        return Err("BILL_BAD_AMOUNT: payment amount must be greater than zero".into());
    }
    let bill: Option<(String, i64, i64, String, String, bool)> = sqlx::query_as(
        "SELECT v.name, b.total_cents, b.amount_paid_cents, b.status, b.bill_date, b.is_voided
         FROM bills b JOIN vendors v ON v.id = b.vendor_id WHERE b.id = ?1",
    )
    .bind(input.bill_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err)?;
    let (vendor, total, paid, status, _bill_date, voided) = bill.ok_or_else(|| format!("BILL_NOT_FOUND: bill {} does not exist", input.bill_id))?;
    if voided {
        return Err(format!("BILL_NOT_OPEN: this bill from {vendor} is voided"));
    }
    if status != "UNPAID" && status != "PARTIAL" {
        return Err(format!("BILL_NOT_OPEN: this bill from {vendor} is {status}; only open bills can be paid"));
    }
    let open_balance = total - paid;
    if amount > open_balance {
        return Err(format!("BILL_OVERPAYMENT: payment of {} exceeds the open balance of {}", format_cents(amount), format_cents(open_balance)));
    }
    // A bill may be paid before its date (paying a vendor ahead of the bill), as QuickBooks allows.
    let account_type: Option<String> = sqlx::query_scalar("SELECT account_type FROM chart_of_accounts WHERE id = ?1")
        .bind(input.payment_account_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(db_err)?;
    if !matches!(account_type.as_deref(), Some("BANK") | Some("CREDIT_CARD")) {
        return Err("BILL_BAD_PAYMENT_ACCOUNT: pay bills from a Bank or Credit Card account".into());
    }

    if input.to_be_printed && (kind != "STANDARD" || account_type.as_deref() != Some("BANK")) {
        return Err("PRINT_NOT_A_CHECK: only a check from a bank account can be printed later".into());
    }
    let payment_id: i64 = sqlx::query_scalar(
        "INSERT INTO bill_payments (bill_id, payment_date, amount_cents, payment_account_id, reference, kind, to_be_printed)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) RETURNING id",
    )
    .bind(input.bill_id)
    .bind(input.payment_date)
    .bind(input.amount_cents)
    .bind(input.payment_account_id)
    // A check waiting to print gets its number when it prints.
    .bind(if input.to_be_printed { None } else { clean(input.reference.as_deref()) })
    .bind(kind)
    .bind(input.to_be_printed)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_err)?;

    let ap_account = system_account(tx, "ACCOUNTS_PAYABLE").await?;
    let entry = JournalEntry {
        id: None,
        date: input.payment_date,
        description: format!("Bill Payment - {vendor}"),
        lines: vec![JournalLine::debit(ap_account, amount), JournalLine::credit(input.payment_account_id, amount)],
        currency: None,
    };
    let entry_id = post_entry_in_tx(tx, &entry, EntrySource::BillPayment(payment_id)).await?;

    sqlx::query("UPDATE bill_payments SET journal_entry_id = ?1 WHERE id = ?2").bind(entry_id).bind(payment_id).execute(&mut **tx).await.map_err(db_err)?;

    let new_paid = paid + amount;
    sqlx::query("UPDATE bills SET amount_paid_cents = ?1, status = ?2 WHERE id = ?3")
        .bind(new_paid)
        .bind(if new_paid == total { "PAID" } else { "PARTIAL" })
        .bind(input.bill_id)
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    Ok(payment_id)
}

// ------------------------------------------------------------------------------------------------
// Expenses & checks
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SplitLineInput {
    pub account_id: i64,
    pub amount_cents: Cents,
    pub memo: Option<String>,
    #[serde(default)]
    pub class_id: Option<i64>,
    /// The customer or job this cost is for (job costing); it doesn't change how the line posts.
    #[serde(default)]
    pub customer_id: Option<i64>,
    /// Whether to invoice this cost to its customer or job (Sales › Bill Costs). Without a
    /// customer a line is never billable; left out, it follows Preferences › Time & Expenses ›
    /// "Mark all expenses as billable".
    #[serde(default)]
    pub billable: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpenseInput {
    /// `EXPENSE` (paid by bank or card), `CHECK` (written from a bank account) or `CARD_CREDIT`
    /// (a refund or credit from a vendor onto a credit card).
    pub kind: String,
    pub payee_name: Option<String>,
    pub payment_account_id: i64,
    pub expense_date: NaiveDate,
    pub check_number: Option<String>,
    /// The kind of payment; taken from `payment_method_id` when that is given.
    pub payment_method: Option<String>,
    /// The Payment Method list entry ("Visa").
    #[serde(default)]
    pub payment_method_id: Option<i64>,
    pub memo: Option<String>,
    pub lines: Vec<SplitLineInput>,
    /// Set when paid in a foreign currency; line amounts are then in that currency.
    #[serde(default)]
    pub currency: Option<ForeignCurrency>,
    /// Discount and charge lines among the split lines (`purchase_lines`).
    #[serde(default)]
    pub form_lines: Vec<crate::purchase_lines::PurchaseFormLineInput>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ExpenseView {
    pub id: i64,
    /// `EXPENSE`, `CHECK` or `CARD_CREDIT`. A card credit's total is positive, like a charge's.
    pub kind: String,
    pub payee_name: Option<String>,
    pub payment_account_id: i64,
    pub expense_date: String,
    pub check_number: Option<String>,
    pub payment_method: Option<String>,
    pub payment_method_id: Option<i64>,
    pub memo: Option<String>,
    pub total_cents: Cents,
    pub line_count: i64,
    pub category_account_id: Option<i64>,
    pub journal_entry_id: Option<i64>,
    pub is_voided: bool,
    /// `None` for home-currency expenses; `total_cents` is then already home currency.
    pub currency_code: Option<String>,
    pub exchange_rate_e6: Option<i64>,
    pub home_total_cents: Cents,
    /// Waiting in File › Print Forms › Checks (a queued check has no number yet).
    pub to_be_printed: bool,
}

const EXPENSE_SELECT: &str = "
    SELECT x.id, CASE WHEN x.is_credit = 1 THEN 'CARD_CREDIT' ELSE x.kind END AS kind, COALESCE(v.name, o.name) AS payee_name, x.payment_account_id, x.expense_date, x.check_number,
           x.payment_method, x.payment_method_id, x.memo, x.total_cents, x.currency_code, x.exchange_rate_e6,
           COALESCE(x.home_total_cents, x.total_cents) AS home_total_cents,
           (SELECT COUNT(*) FROM expense_lines WHERE expense_id = x.id) AS line_count,
           (SELECT CASE WHEN COUNT(DISTINCT account_id) = 1 THEN MAX(account_id) END
            FROM expense_lines WHERE expense_id = x.id) AS category_account_id,
           x.journal_entry_id, x.is_voided, x.to_be_printed
    FROM expenses x LEFT JOIN vendors v ON v.id = x.vendor_id LEFT JOIN other_names o ON o.id = x.other_name_id";

/// Records an expense or check (Dr each split account / Cr the payment account) or a card credit
/// (Dr the card / Cr each split account), atomically.
pub async fn post_expense(pool: &SqlitePool, input: ExpenseInput) -> Result<ExpenseView, String> {
    let mut tx = crate::ledger::begin_write(pool).await.map_err(db_err)?;
    let (id, _) = match write_expense(&mut tx, &input).await {
        Ok(ids) => ids,
        Err(err) => return Err(rollback(tx, err).await),
    };
    crate::ledger::commit_write(tx).await.map_err(db_err)?;
    sqlx::query_as::<_, ExpenseView>(sqlx::AssertSqlSafe(format!("{EXPENSE_SELECT} WHERE x.id = ?1"))).bind(id).fetch_one(pool).await.map_err(db_err)
}

/// Writes and posts an expense inside the caller's transaction; returns (expense id, entry id).
/// Bank feed approvals use this so an approved outflow is a real Expense document.
pub(crate) async fn write_expense(tx: &mut Transaction<'_, Sqlite>, input: &ExpenseInput) -> Result<(i64, i64), String> {
    // A card credit is stored as an EXPENSE flagged as a credit and posts the other way round.
    let (kind, is_credit, source): (&str, bool, fn(i64) -> EntrySource) = match input.kind.as_str() {
        "EXPENSE" => ("EXPENSE", false, EntrySource::Expense),
        "CARD_CREDIT" => ("EXPENSE", true, EntrySource::Expense),
        "CHECK" => ("CHECK", false, EntrySource::Check),
        other => return Err(format!("EXP_BAD_KIND: unknown expense kind '{other}'")),
    };
    if input.lines.is_empty() {
        return Err("EXP_NO_ITEMS: add at least one split line".into());
    }
    sum_split_lines(input.lines.iter().map(|l| l.amount_cents.get()), "EXP")?;
    let splits: Vec<i64> = input.lines.iter().map(|l| l.amount_cents.get()).collect();
    let (form_amounts, total) = crate::purchase_lines::lay_out(&splits, &input.form_lines, "EXP")?;
    crate::purchase_lines::check(tx, &input.form_lines, "EXP").await?;
    if let Some(method) = clean(input.payment_method.as_deref()).filter(|_| input.payment_method_id.is_none()) {
        if !crate::invoices::PAYMENT_METHODS.contains(&method) {
            return Err(format!("EXP_BAD_METHOD: unknown payment method '{method}'"));
        }
    }
    let account_type: Option<String> = sqlx::query_scalar("SELECT account_type FROM chart_of_accounts WHERE id = ?1")
        .bind(input.payment_account_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(db_err)?;
    match (kind, is_credit, account_type.as_deref()) {
        ("CHECK", _, Some("BANK")) | ("EXPENSE", false, Some("BANK" | "CREDIT_CARD")) | ("EXPENSE", true, Some("CREDIT_CARD")) => {}
        ("CHECK", _, _) => return Err("EXP_BAD_PAYMENT_ACCOUNT: checks are written from a Bank account".into()),
        (_, true, _) => return Err("EXP_BAD_PAYMENT_ACCOUNT: a card credit goes to a Credit Card account".into()),
        _ => return Err("EXP_BAD_PAYMENT_ACCOUNT: pay expenses from a Bank or Credit Card account".into()),
    }
    // The payee: a vendor by that name, else an other name (`other_names`), else a new vendor.
    let other_name_id = match clean(input.payee_name.as_deref()) {
        Some(name) => crate::other_names::payee(tx, name).await?,
        None => None,
    };
    let vendor_id = match (clean(input.payee_name.as_deref()), other_name_id) {
        (Some(name), None) => Some(find_or_create_named(tx, Party::Vendor, name).await?),
        _ => None,
    };
    let check_number = if kind == "CHECK" { clean(input.check_number.as_deref()) } else { None };
    let (method_id, method) = crate::profile_lists::resolve_payment_method(tx, input.payment_method_id, clean(input.payment_method.as_deref()), "EXP").await?;
    let memo = match clean(input.memo.as_deref()) {
        Some(memo) => Some(memo.to_string()),
        None if kind == "CHECK" => check_memo(tx, vendor_id).await?,
        None => None,
    };

    // Journal lines in the document's currency; the ledger converts foreign ones to home currency.
    // A charge debits each split and credits the payment account; a card credit is the reverse.
    let split = |account, cents| if is_credit { JournalLine::credit(account, cents) } else { JournalLine::debit(account, cents) };
    let mut lines: Vec<JournalLine> =
        input.lines.iter().map(|line| split(line.account_id, line.amount_cents.get()).with_memo(line.memo.as_deref()).with_class(line.class_id)).collect();
    lines.extend(crate::purchase_lines::journal_lines(&input.form_lines, &form_amounts, !is_credit));
    // The payment line stays last: the home-currency total is read from it.
    lines.push(if is_credit { JournalLine::debit(input.payment_account_id, total) } else { JournalLine::credit(input.payment_account_id, total) });
    let home_total = match &input.currency {
        Some(currency) => {
            currency.validate()?;
            convert_lines(&lines, currency.exchange_rate_e6)?.last().map(|l| l.0.get() + l.1.get())
        }
        None => None,
    };

    let expense_id: i64 = sqlx::query_scalar(
        "INSERT INTO expenses
            (kind, vendor_id, payment_account_id, expense_date, check_number, payment_method, memo, total_cents,
             currency_code, exchange_rate_e6, home_total_cents, is_credit, payment_method_id, other_name_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14) RETURNING id",
    )
    .bind(kind)
    .bind(vendor_id)
    .bind(input.payment_account_id)
    .bind(input.expense_date)
    .bind(check_number)
    .bind(method)
    .bind(memo.as_deref())
    .bind(total)
    .bind(input.currency.as_ref().map(|c| c.code.as_str()))
    .bind(input.currency.as_ref().map(|c| c.exchange_rate_e6))
    .bind(home_total)
    .bind(is_credit)
    .bind(method_id)
    .bind(other_name_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_err)?;

    for (idx, line) in input.lines.iter().enumerate() {
        if let Some(job) = line.customer_id {
            crate::job_reports::check_job(tx, job, &format!("EXP: split line {}", idx + 1)).await?;
        }
        let billable = is_billable(tx, line.billable, line.customer_id, Some(line.account_id)).await?;
        sqlx::query(
            "INSERT INTO expense_lines (expense_id, line_number, account_id, amount_cents, memo, class_id, customer_id, is_billable) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )
        .bind(expense_id)
        .bind(idx as i64 + 1)
        .bind(line.account_id)
        .bind(line.amount_cents)
        .bind(clean(line.memo.as_deref()))
        .bind(line.class_id)
        .bind(line.customer_id)
        .bind(billable)
        .execute(&mut **tx)
        .await
        .map_err(|e| format!("{} (split line {})", db_err(e), idx + 1))?;
    }

    crate::purchase_lines::write(tx, crate::purchase_lines::PurchaseDoc::Expense, expense_id, &input.form_lines, &form_amounts).await?;

    let payee = clean(input.payee_name.as_deref()).map(|p| format!(" - {p}")).unwrap_or_default();
    let label = match (kind, check_number) {
        ("CHECK", Some(n)) => format!("Check #{n}{payee}"),
        ("CHECK", None) => format!("Check{payee}"),
        _ if is_credit => format!("Credit Card Credit{payee}"),
        _ => format!("Expense{payee}"),
    };
    let description = match clean(input.memo.as_deref()) {
        Some(m) if payee.is_empty() => format!("{label}: {m}"),
        _ => label,
    };
    let entry = JournalEntry { id: None, date: input.expense_date, description, lines, currency: input.currency.clone() };
    let entry_id = post_entry_in_tx(tx, &entry, source(expense_id)).await?;
    sqlx::query("UPDATE expenses SET journal_entry_id = ?1 WHERE id = ?2").bind(entry_id).bind(expense_id).execute(&mut **tx).await.map_err(db_err)?;
    Ok((expense_id, entry_id))
}

pub async fn list_expenses(pool: &SqlitePool) -> Result<Vec<ExpenseView>, String> {
    sqlx::query_as::<_, ExpenseView>(sqlx::AssertSqlSafe(format!("{EXPENSE_SELECT} ORDER BY x.expense_date DESC, x.id DESC")))
        .fetch_all(pool)
        .await
        .map_err(db_err)
}

/// Checks waiting in the print queue, oldest first; only those from `account_id` when given.
pub(crate) async fn list_to_print(pool: &SqlitePool, account_id: Option<i64>) -> Result<Vec<ExpenseView>, String> {
    sqlx::query_as::<_, ExpenseView>(sqlx::AssertSqlSafe(format!(
        "{EXPENSE_SELECT} WHERE x.to_be_printed = 1 AND x.is_voided = 0 AND (?1 IS NULL OR x.payment_account_id = ?1)
         ORDER BY x.expense_date, x.id"
    )))
    .bind(account_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)
}

async fn system_account(tx: &mut Transaction<'_, Sqlite>, account_type: &str) -> Result<i64, String> {
    sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_type = ?1 AND is_system = 1 ORDER BY id LIMIT 1")
        .bind(account_type)
        .fetch_optional(&mut **tx)
        .await
        .map_err(db_err)?
        .ok_or_else(|| format!("COA_SYSTEM_ACCOUNT_MISSING: no system {account_type} account"))
}

#[cfg(test)]
mod tests;
