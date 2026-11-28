//! Accounting › Clean Up Books › Subledgers vs. ledger: one check that sets each control account
//! beside the report that should explain it, as of a date.
//!
//! * **Accounts Receivable** against the A/R Aging total.
//! * **Accounts Payable** against the A/P Aging total.
//! * **Inventory asset accounts** against the Inventory Valuation total.
//!
//! The subledger totals come from the reports themselves ([`report_center::aging`] and
//! [`report_center::inventory_valuation`]), so the check compares what the user would print, not a
//! second copy of the same sum. When a pair differs, the transactions behind the difference are
//! listed: for each posted entry, what it put on the control accounts is compared with what the
//! documents posted by that entry (invoice, payment, credit, refund, bill, …) put in the aging
//! report. An entry with no document behind it, such as a journal entry made straight to Accounts
//! Receivable, shows with nothing on the subledger side. Anything the per-entry comparison can't
//! place is reported as `unexplained_cents` rather than hidden.
//!
//! The check only reads. It posts nothing and changes nothing.

use std::collections::{BTreeMap, HashMap};

use chrono::NaiveDate;
use serde::Serialize;
use sqlx::SqlitePool;

use crate::ledger::db_err;
use crate::report_center;

fn overflow() -> String {
    "TIEOUT_OVERFLOW: amount out of range".to_string()
}

fn add(a: i64, b: i64) -> Result<i64, String> {
    a.checked_add(b).ok_or_else(overflow)
}

fn sub(a: i64, b: i64) -> Result<i64, String> {
    a.checked_sub(b).ok_or_else(overflow)
}

/// A control account and its balance as of the date, signed so that a normal balance is positive
/// (debits for A/R and inventory, credits for A/P).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlAccount {
    pub account_id: i64,
    pub account_name: String,
    pub balance_cents: i64,
}

/// A posted entry whose amount on the control accounts differs from what the subledger holds for it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TieOutDifference {
    pub journal_entry_id: i64,
    pub entry_number: i64,
    pub entry_date: String,
    pub source_type: String,
    pub memo: Option<String>,
    pub party_name: Option<String>,
    /// Inventory only: the asset account the difference is on.
    pub account_name: Option<String>,
    pub ledger_cents: i64,
    pub subledger_cents: i64,
    pub difference_cents: i64,
    /// `REVALUATION` for a currency revaluation or its next-day reversal: an adjustment the aging
    /// report doesn't carry by design, not a mistake to fix.
    pub note: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TieOutSection {
    /// `RECEIVABLE`, `PAYABLE` or `INVENTORY`.
    pub kind: &'static str,
    pub accounts: Vec<ControlAccount>,
    /// The control accounts' total.
    pub ledger_cents: i64,
    /// The report's total: A/R Aging, A/P Aging or Inventory Valuation.
    pub subledger_cents: i64,
    pub difference_cents: i64,
    pub differences: Vec<TieOutDifference>,
    /// The part of `difference_cents` the listed transactions don't account for. Zero unless a
    /// document and its entry disagree in a way the per-entry comparison can't see (for example
    /// different dates).
    pub unexplained_cents: i64,
    /// The totals agree and no transaction differs. Two stray entries that cancel leave the totals
    /// equal but are still listed, so the section does not agree.
    pub agrees: bool,
}

impl TieOutSection {
    fn checked(mut self) -> Self {
        self.agrees = self.difference_cents == 0 && self.unexplained_cents == 0 && self.differences.is_empty();
        self
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TieOut {
    pub as_of: NaiveDate,
    pub sections: Vec<TieOutSection>,
    /// Every control account agrees with its report, total and transaction by transaction.
    pub ties_out: bool,
}

/// One side of the receivable or payable comparison.
struct Party {
    kind: &'static str,
    account_type: &'static str,
    /// What a journal line adds to the control balance.
    line_sign: &'static str,
    /// `(journal_entry_id, cents)` for every document the aging report counts, signed the way the
    /// report signs it. Each branch repeats the report's own conditions.
    documents: &'static str,
    payable: bool,
}

const RECEIVABLE: Party = Party {
    kind: "RECEIVABLE",
    account_type: "ACCOUNTS_RECEIVABLE",
    line_sign: "l.debit_cents - l.credit_cents",
    documents: "
        SELECT i.journal_entry_id AS entry_id, COALESCE(i.home_total_cents, i.total_cents) AS cents
        FROM invoices i
        WHERE i.is_voided = 0 AND i.journal_entry_id IS NOT NULL AND i.issue_date <= ?1
        UNION ALL
        SELECT p.journal_entry_id, -COALESCE(p.ar_relief_cents, p.amount_cents)
        FROM invoice_payments p JOIN invoices i ON i.id = p.invoice_id
        WHERE p.is_voided = 0 AND p.journal_entry_id IS NOT NULL AND p.payment_date <= ?1
          AND i.is_voided = 0 AND i.journal_entry_id IS NOT NULL AND i.issue_date <= ?1
        UNION ALL
        SELECT b.journal_entry_id,
               COALESCE((SELECT p.ar_relief_cents FROM invoice_payments p WHERE p.id = b.invoice_payment_id), b.amount_cents)
        FROM bounced_checks b JOIN invoices i ON i.id = b.invoice_id
        WHERE b.is_voided = 0 AND b.bounce_date <= ?1
          AND i.is_voided = 0 AND i.journal_entry_id IS NOT NULL AND i.issue_date <= ?1
        UNION ALL
        SELECT m.journal_entry_id, -m.total_cents
        FROM credit_memos m
        WHERE m.is_voided = 0 AND m.refund_account_id IS NULL AND m.journal_entry_id IS NOT NULL AND m.credit_date <= ?1
        UNION ALL
        SELECT r.journal_entry_id, r.amount_cents
        FROM credit_refunds r
        JOIN journal_entries e ON e.id = r.journal_entry_id
        JOIN credit_memos m ON m.id = r.credit_memo_id
        WHERE e.is_voided = 0 AND r.refund_date <= ?1
          AND m.is_voided = 0 AND m.refund_account_id IS NULL AND m.credit_date <= ?1",
    payable: false,
};

const PAYABLE: Party = Party {
    kind: "PAYABLE",
    account_type: "ACCOUNTS_PAYABLE",
    line_sign: "l.credit_cents - l.debit_cents",
    documents: "
        SELECT b.journal_entry_id AS entry_id, b.total_cents AS cents
        FROM bills b
        WHERE b.is_voided = 0 AND b.journal_entry_id IS NOT NULL AND b.bill_date <= ?1
        UNION ALL
        SELECT p.journal_entry_id, -p.amount_cents
        FROM bill_payments p JOIN bills b ON b.id = p.bill_id
        WHERE p.is_voided = 0 AND p.journal_entry_id IS NOT NULL AND p.payment_date <= ?1
          AND b.is_voided = 0 AND b.journal_entry_id IS NOT NULL AND b.bill_date <= ?1
        UNION ALL
        SELECT c.journal_entry_id, -c.total_cents
        FROM vendor_credits c
        WHERE c.is_voided = 0 AND c.journal_entry_id IS NOT NULL AND c.credit_date <= ?1
        UNION ALL
        SELECT r.journal_entry_id, r.amount_cents
        FROM vendor_credit_refunds r
        JOIN journal_entries e ON e.id = r.journal_entry_id
        JOIN vendor_credits c ON c.id = r.vendor_credit_id
        WHERE e.is_voided = 0 AND r.refund_date <= ?1
          AND c.is_voided = 0 AND c.credit_date <= ?1",
    payable: true,
};

type Header = (i64, String, String, Option<String>, Option<String>);

/// Number, date, type, memo and name of each entry, in one query.
async fn headers(pool: &SqlitePool, ids: &[i64]) -> Result<HashMap<i64, Header>, String> {
    let ids = serde_json::to_string(ids).map_err(|e| e.to_string())?;
    Ok(sqlx::query_as::<_, (i64, i64, String, String, Option<String>, Option<String>)>(
        "SELECT e.id, e.entry_number, e.entry_date, e.source_type, e.memo, p.party_name
         FROM journal_entries e LEFT JOIN v_entry_party p ON p.journal_entry_id = e.id
         WHERE e.id IN (SELECT value FROM json_each(?1))",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
    .map_err(db_err)?
    .into_iter()
    .map(|(id, number, date, source, memo, party)| (id, (number, date, source, memo, party)))
    .collect())
}

async fn party_section(pool: &SqlitePool, party: &Party, as_of: NaiveDate) -> Result<TieOutSection, String> {
    let line_sign = party.line_sign;
    let accounts: Vec<(i64, String, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT a.id, COALESCE(a.account_number || ' ', '') || a.name,
                COALESCE((SELECT SUM({line_sign}) FROM v_posted_lines l WHERE l.account_id = a.id AND l.entry_date <= ?2), 0)
         FROM chart_of_accounts a WHERE a.account_type = ?1
         ORDER BY a.account_number, a.name"
    )))
    .bind(party.account_type)
    .bind(as_of)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let mut ledger_cents = 0i64;
    for (_, _, balance) in &accounts {
        ledger_cents = add(ledger_cents, *balance)?;
    }
    let subledger_cents = report_center::aging(pool, party.payable, as_of).await?.total_cents.get();

    // What each live entry put on the control accounts. A voided entry and the entry that reverses
    // it cancel on the same date, and the document is gone from the report, so both are left out.
    let ledger: Vec<(i64, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT l.journal_entry_id, SUM({line_sign})
         FROM journal_lines l
         JOIN journal_entries e ON e.id = l.journal_entry_id
         JOIN chart_of_accounts a ON a.id = l.account_id
         WHERE e.status = 'POSTED' AND e.entry_date <= ?2 AND a.account_type = ?1
           AND e.is_voided = 0
           AND NOT EXISTS (SELECT 1 FROM journal_entries o WHERE o.id = e.reverses_entry_id AND o.is_voided = 1)
         GROUP BY l.journal_entry_id"
    )))
    .bind(party.account_type)
    .bind(as_of)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let documents: Vec<(i64, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT entry_id, SUM(cents) FROM ({}) GROUP BY entry_id",
        party.documents
    )))
    .bind(as_of)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    // entry → (ledger, subledger)
    let mut pairs: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
    for (entry, cents) in ledger {
        pairs.entry(entry).or_default().0 = cents;
    }
    let mut placed_cents = 0i64;
    for (entry, cents) in documents {
        pairs.entry(entry).or_default().1 = cents;
        placed_cents = add(placed_cents, cents)?;
    }
    let differing: Vec<(i64, i64, i64)> = pairs.into_iter().filter(|(_, (l, s))| l != s).map(|(e, (l, s))| (e, l, s)).collect();
    let headers = headers(pool, &differing.iter().map(|d| d.0).collect::<Vec<_>>()).await?;
    let revaluations: std::collections::HashSet<i64> =
        sqlx::query_scalar("SELECT journal_entry_id FROM fx_revaluations UNION SELECT reversal_entry_id FROM fx_revaluations")
            .fetch_all(pool)
            .await
            .map_err(db_err)?
            .into_iter()
            .collect();
    let mut differences = Vec::with_capacity(differing.len());
    for (entry, l, s) in differing {
        let (entry_number, entry_date, source_type, memo, party_name) =
            headers.get(&entry).cloned().ok_or_else(|| format!("TIEOUT_NO_ENTRY: entry {entry} is missing"))?;
        differences.push(TieOutDifference {
            journal_entry_id: entry,
            entry_number,
            entry_date,
            source_type,
            memo,
            party_name,
            account_name: None,
            ledger_cents: l,
            subledger_cents: s,
            difference_cents: sub(l, s)?,
            note: revaluations.contains(&entry).then_some("REVALUATION"),
        });
    }
    differences.sort_by(|a, b| (&a.entry_date, a.entry_number).cmp(&(&b.entry_date, b.entry_number)));

    Ok(TieOutSection {
        kind: party.kind,
        accounts: accounts.into_iter().map(|(account_id, account_name, balance_cents)| ControlAccount { account_id, account_name, balance_cents }).collect(),
        ledger_cents,
        subledger_cents,
        difference_cents: sub(ledger_cents, subledger_cents)?,
        differences,
        // Live entries sum to the control balance, so what's left over is the gap between the
        // documents placed on entries and the report's own total.
        unexplained_cents: sub(placed_cents, subledger_cents)?,
        agrees: false,
    }
    .checked())
}

/// The inventory asset accounts against Inventory Valuation, with the per-entry differences Clean
/// Up Books already finds ([`crate::cleanup::compare_inventory`]).
async fn inventory_section(pool: &SqlitePool, as_of: NaiveDate) -> Result<TieOutSection, String> {
    let compared = crate::cleanup::compare_inventory(pool, as_of).await?;
    let subledger_cents = report_center::inventory_valuation(pool, as_of).await?.total_asset_value_cents.get();
    let ledger_cents = compared.total_balance_cents;
    let difference_cents = sub(ledger_cents, subledger_cents)?;
    let mut listed = 0i64;
    let mut differences = Vec::with_capacity(compared.differences.len());
    for d in compared.differences {
        listed = add(listed, d.difference_cents)?;
        differences.push(TieOutDifference {
            journal_entry_id: d.journal_entry_id,
            entry_number: d.entry_number,
            entry_date: d.entry_date,
            source_type: d.source_type,
            memo: d.memo,
            party_name: d.party_name,
            account_name: Some(d.account_name),
            ledger_cents: d.ledger_cents,
            subledger_cents: d.stock_cents,
            difference_cents: d.difference_cents,
            note: None,
        });
    }
    Ok(TieOutSection {
        kind: "INVENTORY",
        accounts: compared
            .accounts
            .into_iter()
            .map(|a| ControlAccount { account_id: a.account_id, account_name: a.account_name, balance_cents: a.balance_cents })
            .collect(),
        ledger_cents,
        subledger_cents,
        difference_cents,
        differences,
        unexplained_cents: sub(difference_cents, listed)?,
        agrees: false,
    }
    .checked())
}

/// Accounts Receivable, Accounts Payable and the inventory asset accounts, each beside its report
/// total as of `as_of`, with the transactions behind any difference.
pub async fn tie_out(pool: &SqlitePool, as_of: NaiveDate) -> Result<TieOut, String> {
    let sections = vec![party_section(pool, &RECEIVABLE, as_of).await?, party_section(pool, &PAYABLE, as_of).await?, inventory_section(pool, as_of).await?];
    let ties_out = sections.iter().all(|s| s.agrees);
    Ok(TieOut { as_of, sections, ties_out })
}

#[cfg(test)]
mod tests;
