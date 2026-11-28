//! Fixtures here are synthetic: a made-up pottery business written for these tests, laid out the
//! way the Export data tool's workbooks are (title rows, then the column headings).

use std::io::Write;
use std::path::Path;

use super::*;
use crate::qbw_ledger_import::{auto_map_accounts, batch_summary, post_batch, stage, ImportMode, PostLedgerInput};
use crate::report_import::tests::{workbook, X};

type Row = Vec<Option<X>>;

fn t(text: &'static str) -> Option<X> {
    Some(X::T(text))
}

fn n(number: &'static str) -> Option<X> {
    Some(X::N(number))
}

fn titled(report: &'static str, period: &'static str, rows: Vec<Row>) -> Vec<u8> {
    let mut all = vec![vec![t("Harbor Lane Pottery")], vec![t(report)], vec![t(period)], vec![]];
    all.extend(rows);
    workbook(&all)
}

/// Opening investment, two invoices, a bill, one customer payment and the bill's payment.
fn journal() -> Vec<u8> {
    let line = |account: &'static str, debit: Option<X>, credit: Option<X>| vec![None, None, None, None, None, t(account), debit, credit];
    titled(
        "Journal",
        "All Dates",
        vec![
            vec![t("Date"), t("Transaction Type"), t("Num"), t("Name"), t("Memo/Description"), t("Account"), t("Debit"), t("Credit")],
            vec![t("01/02/2025"), t("Journal Entry"), t("1"), None, t("Owner investment"), t("Checking"), n("5000"), None],
            line("Owner's Equity", None, n("5000")),
            vec![t("01/05/2025"), t("Invoice"), t("101"), t("Maple Street Cafe"), None, t("Accounts Receivable (A/R)"), n("400"), None],
            line("Sales", None, n("400")),
            vec![t("01/08/2025"), t("Bill"), t("RC-77"), t("Riverbend Clay Supply"), None, t("Accounts Payable (A/P)"), None, n("180.5")],
            line("Studio Supplies", n("180.5"), None),
            vec![t("01/12/2025"), t("Invoice"), t("102"), t("Maple Street Cafe"), None, t("Accounts Receivable (A/R)"), n("250"), None],
            line("Sales", None, n("250")),
            vec![t("01/20/2025"), t("Payment"), t("5512"), t("Maple Street Cafe"), None, t("Checking"), n("400"), None],
            line("Accounts Receivable (A/R)", None, n("400")),
            vec![t("01/25/2025"), t("Bill Payment (Check)"), t("204"), t("Riverbend Clay Supply"), None, t("Checking"), None, n("180.5")],
            line("Accounts Payable (A/P)", n("180.5"), None),
        ],
    )
}

fn balance_sheet(checking: &'static str) -> Vec<u8> {
    let row = |label: &'static str, amount: Option<X>| vec![t(label), amount];
    titled(
        "Balance Sheet",
        "As of January 31, 2025",
        vec![
            vec![None, t("Total")],
            row("ASSETS", None),
            row("Current Assets", None),
            row("Bank Accounts", None),
            row("Checking", n(checking)),
            row("Total Bank Accounts", n(checking)),
            row("Accounts Receivable", None),
            row("Accounts Receivable (A/R)", n("250")),
            row("Total Accounts Receivable", n("250")),
            row("Total Current Assets", n("5469.5")),
            row("TOTAL ASSETS", n("5469.5")),
            row("LIABILITIES AND EQUITY", None),
            row("Liabilities", None),
            row("Total Liabilities", None),
            row("Equity", None),
            row("Owner's Equity", n("5000")),
            row("Retained Earnings", None),
            row("Net Income", n("469.5")),
            row("Total Equity", n("5469.5")),
            row("TOTAL LIABILITIES AND EQUITY", n("5469.5")),
        ],
    )
}

fn customers() -> Vec<u8> {
    titled(
        "Customer Contact List",
        "",
        vec![
            vec![t("Customer"), t("Phone Numbers"), t("Email"), t("Full Name"), t("Billing Address")],
            vec![t("Maple Street Cafe"), t("555-0142"), t("orders@maplestreet.example"), t("Dana Whitfield"), t("12 Maple Street")],
        ],
    )
}

fn suppliers() -> Vec<u8> {
    titled(
        "Supplier Contact List",
        "",
        vec![vec![t("Supplier"), t("Phone Numbers"), t("Email")], vec![t("Riverbend Clay Supply"), t("555-0177"), t("sales@riverbend.example")]],
    )
}

fn profit_and_loss() -> Vec<u8> {
    titled(
        "Profit and Loss",
        "January 2025",
        vec![vec![None, t("Total")], vec![t("Income"), None], vec![t("Sales"), n("650")], vec![t("Total Income"), n("650")]],
    )
}

fn employees() -> Vec<u8> {
    titled("Employee Contact List", "", vec![vec![t("Employee"), t("Phone Numbers")], vec![t("Jo Marsh"), t("555-0101")]])
}

fn general_ledger() -> Vec<u8> {
    titled(
        "General Ledger",
        "All Dates",
        vec![
            vec![t("Date"), t("Transaction Type"), t("Num"), t("Name"), t("Memo/Description"), t("Split"), t("Debit"), t("Credit"), t("Balance")],
            vec![t("Checking")],
            vec![t("01/02/2025"), t("Journal Entry"), t("1"), None, None, t("Owner's Equity"), n("5000"), None, n("5000")],
        ],
    )
}

fn archive(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, body) in files {
        zip.start_file(*name, options).unwrap();
        zip.write_all(body).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn whole_archive(checking: &'static str) -> Vec<u8> {
    archive(&[
        ("General_ledger.xlsx", general_ledger()),
        ("Profit_and_loss.xlsx", profit_and_loss()),
        ("Balance_sheet.xlsx", balance_sheet(checking)),
        ("Journal.xlsx", journal()),
        ("Customers.xlsx", customers()),
        ("Employees.xlsx", employees()),
        ("Suppliers.xlsx", suppliers()),
    ])
}

async fn balance(pool: &sqlx::SqlitePool, name: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(l.debit_cents - l.credit_cents), 0) FROM v_posted_lines l JOIN chart_of_accounts a ON a.id = l.account_id WHERE a.name = ?1",
    )
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[test]
fn a_balance_sheet_gives_account_types_paths_and_balances() {
    let rows: Vec<Vec<String>> = [
        ("Harbor Lane Pottery", ""),
        ("Balance Sheet", ""),
        ("", "Total"),
        ("ASSETS", ""),
        ("Current Assets", ""),
        ("Bank Accounts", ""),
        ("Checking", "5,220.00"),
        ("Total Bank Accounts", "5,220.00"),
        ("Total Current Assets", "5,220.00"),
        ("Fixed Assets", ""),
        ("Equipment", ""),
        ("Kilns", "3,000.00"),
        ("Wheels", "1,200.00"),
        ("Total Equipment", "4,200.00"),
        ("Total Fixed Assets", "4,200.00"),
        ("TOTAL ASSETS", "9,420.00"),
        ("LIABILITIES AND EQUITY", ""),
        ("Liabilities", ""),
        ("Current Liabilities", ""),
        ("Credit Cards", ""),
        ("Studio Card", "-45.10"),
        ("Total Credit Cards", "-45.10"),
        ("Total Current Liabilities", "-45.10"),
        ("Total Liabilities", "-45.10"),
        ("Equity", ""),
        ("Owner's Equity", "9,000.00"),
        ("Retained Earnings", "120.00"),
        ("Net Income", "345.10"),
        ("Total Equity", "9,465.10"),
        ("TOTAL LIABILITIES AND EQUITY", "9,420.00"),
    ]
    .iter()
    .map(|(a, b)| vec![a.to_string(), b.to_string()])
    .collect();
    let accounts = balance_sheet_accounts(&rows).unwrap();
    let got: Vec<(&str, &str, Option<i64>)> = accounts.iter().map(|a| (a.path.as_str(), a.kind, a.balance_cents)).collect();
    assert_eq!(
        got,
        vec![
            ("Checking", "Bank", Some(522_000)),
            ("Equipment", "Fixed Asset", None),
            ("Equipment:Kilns", "Fixed Asset", Some(300_000)),
            ("Equipment:Wheels", "Fixed Asset", Some(120_000)),
            ("Studio Card", "Credit Card", Some(-4_510)),
            ("Owner's Equity", "Equity", Some(900_000)),
            // Worked out by the report, so there is nothing to check it against; Net Income is no account.
            ("Retained Earnings", "Equity", None),
        ]
    );
    // An account that is itself called "Total …" is an account, not the end of a group.
    let mut named_total = rows.clone();
    named_total.insert(21, vec!["Total Rewards Card".into(), "450.00".into()]);
    let with_total = balance_sheet_accounts(&named_total).unwrap();
    assert!(with_total.iter().any(|a| (a.path.as_str(), a.kind, a.balance_cents) == ("Total Rewards Card", "Credit Card", Some(45_000))), "{with_total:?}");
    assert_eq!(with_total.len(), accounts.len() + 1);

    // The listing made from it reads back through the report reader with each balance on its own
    // side: a card in credit (negative on the sheet) is a debit balance, equity a credit balance.
    let read = crate::report_import::read_files(&[("sheet.csv".into(), listing(&accounts).unwrap())]).unwrap();
    let stored = |name: &str| read.ledger.accounts.iter().find(|a| a.full_name == name).and_then(|a| a.stored_balance_cents);
    assert_eq!(
        (stored("Checking"), stored("Studio Card"), stored("Owner's Equity"), stored("Retained Earnings")),
        (Some(-522_000), Some(-4_510), Some(900_000), None)
    );

    // A sheet whose sections aren't recognised gives no accounts.
    let mut other_words = rows.clone();
    for row in &mut other_words {
        row[0] = row[0]
            .replace("Bank Accounts", "Cash at bank")
            .replace("Fixed Assets", "Tangible assets")
            .replace("Credit Cards", "Creditors")
            .replace("Equity", "Capital");
    }
    assert_eq!(balance_sheet_accounts(&other_words).unwrap(), Vec::new());

    // A Profit and Loss has the same columns but is not a Balance sheet.
    let mut not_one = rows.clone();
    not_one[1][0] = "Profit and Loss".into();
    assert!(balance_sheet_accounts(&not_one).is_none());
}

#[test]
fn the_archive_is_sorted_into_what_is_read_and_what_is_left_out() {
    let unpacked = unpack("export.zip", &whole_archive("5219.5")).unwrap();
    let names: Vec<&str> = unpacked.files.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, vec!["Balance_sheet.xlsx (account types and balances).csv", "Journal.xlsx", "Customers.xlsx", "Suppliers.xlsx"]);
    let notes = unpacked.notes.join("\n");
    assert!(notes.contains("Balance_sheet.xlsx: Balance sheet, used for 3 account types and 3 balances"), "{notes}");
    assert!(notes.contains("General_ledger.xlsx: General ledger, skipped because the Journal holds the same transactions"), "{notes}");
    assert!(notes.contains("Profit_and_loss.xlsx: not needed, skipped"), "{notes}");
    assert!(notes.contains("Employees.xlsx: not needed, skipped"), "{notes}");

    // Without a Journal the General ledger is the source.
    let unpacked = unpack("export.zip", &archive(&[("General_ledger.xlsx", general_ledger()), ("Customers.xlsx", customers())])).unwrap();
    assert_eq!(unpacked.files.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), vec!["General_ledger.xlsx", "Customers.xlsx"]);
}

#[test]
fn files_that_are_not_an_export_archive_are_refused() {
    assert!(unpack("notes.zip", b"not a zip at all").unwrap_err().starts_with("ARCHIVE_UNREADABLE"));
    let nothing = archive(&[("Profit_and_loss.xlsx", profit_and_loss()), ("readme.txt", b"hello".to_vec())]);
    assert!(unpack("export.zip", &nothing).unwrap_err().starts_with("ARCHIVE_NOTHING_TO_READ"));
    let many: Vec<(String, Vec<u8>)> = (0..=MAX_FILES).map(|i| (format!("f{i}.txt"), Vec::new())).collect();
    let many: Vec<(&str, Vec<u8>)> = many.iter().map(|(name, body)| (name.as_str(), body.clone())).collect();
    assert!(unpack("export.zip", &archive(&many)).unwrap_err().starts_with("ARCHIVE_TOO_MANY_FILES"));
}

/// The row's acceptance test: the archive imports invoices, bills and payments as documents,
/// each payment tied to its invoice or bill, and the balances match the archive's Balance sheet.
#[tokio::test]
async fn the_archive_imports_documents_with_their_payments_and_matches_its_balance_sheet() {
    let bytes = whole_archive("5219.5");
    let unpacked = unpack("export.zip", &bytes).unwrap();
    let read = crate::report_import::read_files(&unpacked.files).unwrap();
    assert_eq!(read.ledger.transactions.len(), 6);
    assert!(read.ledger.unbalanced.is_empty());
    // Types come from the Balance sheet's sections, not guessed from use.
    let kind = |name: &str| read.ledger.accounts.iter().find(|a| a.full_name == name).map(|a| a.account_type);
    assert_eq!((kind("Checking"), kind("Accounts Receivable (A/R)"), kind("Owner's Equity")), (Some("BANK"), Some("ACCOUNTS_RECEIVABLE"), Some("EQUITY")));
    assert_eq!((read.ledger.quality.accounts_with_stored_balance, read.ledger.quality.accounts_matching_stored), (3, 3));

    let pool = crate::db::test_pool().await;
    let batch = stage(&pool, Path::new("/exports/export.zip"), bytes.len() as i64, &read.ledger).await.unwrap();
    let summary = batch_summary(&pool, batch).await.unwrap();
    assert_eq!(summary.source_format, "REPORT");
    assert!(summary.balance_differences.is_empty(), "{:?}", summary.balance_differences);
    auto_map_accounts(&pool, batch).await.unwrap();
    let full = post_batch(&pool, &PostLedgerInput { batch_id: batch, mode: ImportMode::Full }).await.unwrap().full.unwrap();
    assert_eq!((full.invoices, full.payments, full.bills, full.bill_payments, full.journal_entries, full.fell_back), (2, 1, 1, 1, 1, 0), "{full:?}");

    // Documents, with the payment on the invoice it paid and the bill payment on its bill.
    let invoices: Vec<(i64, String, i64, i64)> =
        sqlx::query_as("SELECT invoice_number, status, total_cents, amount_paid_cents FROM invoices ORDER BY invoice_number").fetch_all(&pool).await.unwrap();
    assert_eq!(invoices, vec![(101, "PAID".into(), 40_000, 40_000), (102, "UNPAID".into(), 25_000, 0)]);
    let paid: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT i.invoice_number, p.amount_cents, p.payment_date FROM invoice_payments p JOIN invoices i ON i.id = p.invoice_id WHERE p.is_voided = 0",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(paid, vec![(101, 40_000, "2025-01-20".into())]);
    let bills: Vec<(Option<String>, String, i64)> = sqlx::query_as(
        "SELECT b.bill_number, b.status, (SELECT SUM(p.amount_cents) FROM bill_payments p WHERE p.bill_id = b.id AND p.is_voided = 0) FROM bills b",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(bills, vec![(Some("RC-77".into()), "PAID".into(), 18_050)]);
    let contact: (String, Option<String>) =
        sqlx::query_as("SELECT name, email FROM customers WHERE name = 'Maple Street Cafe'").fetch_one(&pool).await.unwrap();
    assert_eq!(contact.1.as_deref(), Some("orders@maplestreet.example"));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM vendors WHERE name = 'Riverbend Clay Supply' AND email = 'sales@riverbend.example'")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );

    // The books now hold the Balance sheet's balances.
    assert_eq!(balance(&pool, "Checking").await, 521_950);
    assert_eq!(balance(&pool, "Accounts Receivable (A/R)").await + balance(&pool, "Accounts Receivable").await, 25_000);
    assert_eq!(balance(&pool, "Owner's Equity").await, -500_000);
    // And receivables and payables agree with their aging reports.
    let tie = crate::report_center::aging(&pool, false, "2025-01-31".parse().unwrap()).await.unwrap();
    assert_eq!(tie.total_cents.get(), 25_000);
    assert_eq!(crate::report_center::aging(&pool, true, "2025-01-31".parse().unwrap()).await.unwrap().total_cents.get(), 0);
}

#[tokio::test]
async fn a_balance_sheet_that_disagrees_with_the_journal_is_listed_before_posting() {
    let bytes = whole_archive("5300");
    let read = crate::report_import::read_files(&unpack("export.zip", &bytes).unwrap().files).unwrap();
    assert_eq!((read.ledger.quality.accounts_with_stored_balance, read.ledger.quality.accounts_matching_stored), (3, 2));
    let pool = crate::db::test_pool().await;
    let batch = stage(&pool, Path::new("/exports/export.zip"), bytes.len() as i64, &read.ledger).await.unwrap();
    let differences = batch_summary(&pool, batch).await.unwrap().balance_differences;
    assert_eq!(differences.len(), 1, "{differences:?}");
    assert_eq!((differences[0].full_name.as_str(), differences[0].difference_cents.abs()), ("Checking", 8_050));
}
