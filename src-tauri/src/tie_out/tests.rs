use super::*;
use crate::db::test_pool;
use crate::ledger::{JournalEntry, JournalLine};
use crate::money::Cents;

async fn account(pool: &SqlitePool, number: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_number = ?1").bind(number).fetch_one(pool).await.unwrap()
}

async fn control(pool: &SqlitePool, account_type: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_type = ?1 ORDER BY id LIMIT 1").bind(account_type).fetch_one(pool).await.unwrap()
}

fn d(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

fn section<'a>(result: &'a TieOut, kind: &str) -> &'a TieOutSection {
    result.sections.iter().find(|s| s.kind == kind).unwrap()
}

async fn journal(pool: &SqlitePool, date: &str, memo: &str, debit: i64, credit: i64, cents: i64) -> i64 {
    let entry = JournalEntry {
        id: None,
        date: d(date),
        description: memo.into(),
        lines: vec![JournalLine::debit(debit, cents), JournalLine::credit(credit, cents)],
        currency: None,
    };
    crate::ledger::post_journal_entry(pool, entry).await.unwrap()
}

/// An invoice part paid, a credit memo, a bill part paid and a vendor credit: the everyday
/// documents on both sides.
async fn everyday_documents(pool: &SqlitePool) {
    let (checking, services, expense) = (account(pool, "1010").await, account(pool, "4100").await, account(pool, "6250").await);
    let invoice: crate::invoices::InvoiceInput = serde_json::from_value(serde_json::json!({
        "customerName": "Acme", "issueDate": "2026-01-05", "dueDate": "2026-02-04",
        "lines": [{ "description": "Work", "quantityE4": 10_000, "rateCents": 30_000, "incomeAccountId": services }]
    }))
    .unwrap();
    let invoice = crate::invoices::create_and_post_invoice(pool, invoice).await.unwrap().id;
    let payment: crate::invoices::PaymentInput = serde_json::from_value(serde_json::json!({
        "invoiceId": invoice, "depositAccountId": checking, "paymentDate": "2026-01-20", "amountCents": 12_000,
        "paymentMethod": "CHECK", "reference": "1001"
    }))
    .unwrap();
    crate::invoices::record_payment(pool, payment).await.unwrap();
    crate::credits::create_credit_memo(
        pool,
        crate::credits::CreditMemoInput {
            credit_number: None,
            form_lines: Vec::new(),
            customer_name: "Acme".into(),
            credit_date: d("2026-02-01"),
            memo: None,
            refund_account_id: None,
            lines: vec![crate::sales::SalesLineInput {
                product_service_id: None,
                description: "Credit".into(),
                quantity_e4: 10_000,
                rate_cents: Cents(2_000),
                income_account_id: services,
                class_id: None,
                is_taxable: false,
                service_date: None,
            }],
            tax_rate_id: None,
            header: Default::default(),
        },
    )
    .await
    .unwrap();

    let bill: crate::expenses::BillInput = serde_json::from_value(serde_json::json!({
        "vendorName": "Paper Co", "billNumber": "B-1", "billDate": "2026-02-01", "dueDate": "2026-03-01", "totalCents": 9_000,
        "lines": [{ "accountId": expense, "amountCents": 9_000 }]
    }))
    .unwrap();
    let bill = crate::expenses::post_vendor_bill(pool, bill).await.unwrap().id;
    let bill_payment: crate::expenses::BillPaymentInput = serde_json::from_value(
        serde_json::json!({ "billId": bill, "paymentAccountId": checking, "paymentDate": "2026-02-15", "amountCents": 4_000, "reference": "2001" }),
    )
    .unwrap();
    crate::expenses::pay_vendor_bill(pool, bill_payment).await.unwrap();
    crate::credits::create_vendor_credit(
        pool,
        crate::credits::VendorCreditInput {
            form_lines: Vec::new(),
            vendor_name: "Paper Co".into(),
            reference: Some("RMA 7".into()),
            credit_date: d("2026-02-10"),
            memo: None,
            lines: vec![crate::credits::VendorCreditLineInput {
                account_id: expense,
                amount_cents: Cents(2_500),
                memo: None,
                class_id: None,
                customer_id: None,
            }],
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn everyday_documents_tie_out_on_every_date() {
    let pool = test_pool().await;
    everyday_documents(&pool).await;
    for (date, receivable, payable) in [("2026-01-10", 30_000, 0), ("2026-01-31", 18_000, 0), ("2026-02-05", 16_000, 9_000), ("2026-12-31", 16_000, 2_500)] {
        let result = tie_out(&pool, d(date)).await.unwrap();
        assert!(result.ties_out, "{date}: {result:?}");
        let (ar, ap) = (section(&result, "RECEIVABLE"), section(&result, "PAYABLE"));
        assert_eq!((ar.ledger_cents, ar.subledger_cents), (receivable, receivable), "{date}");
        assert_eq!((ap.ledger_cents, ap.subledger_cents), (payable, payable), "{date}");
        for s in &result.sections {
            assert!(s.differences.is_empty(), "{date} {}: {:?}", s.kind, s.differences);
            assert_eq!(s.unexplained_cents, 0, "{date} {}", s.kind);
        }
    }
}

#[tokio::test]
async fn a_journal_entry_to_a_control_account_is_found_and_listed() {
    let pool = test_pool().await;
    everyday_documents(&pool).await;
    let (checking, receivable, payable) = (account(&pool, "1010").await, control(&pool, "ACCOUNTS_RECEIVABLE").await, control(&pool, "ACCOUNTS_PAYABLE").await);
    let lines_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM journal_lines").fetch_one(&pool).await.unwrap();

    // Seed the differences: money booked straight to A/R and A/P with no invoice or bill.
    let to_ar = journal(&pool, "2026-03-01", "Customer deposit booked by hand", checking, receivable, 1_250).await;
    let to_ap = journal(&pool, "2026-03-02", "Vendor accrual booked by hand", account(&pool, "6250").await, payable, 700).await;
    let lines_seeded: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM journal_lines").fetch_one(&pool).await.unwrap();
    assert_eq!(lines_seeded, lines_before + 4);

    let result = tie_out(&pool, d("2026-12-31")).await.unwrap();
    assert!(!result.ties_out);
    let ar = section(&result, "RECEIVABLE");
    assert_eq!((ar.ledger_cents, ar.subledger_cents, ar.difference_cents, ar.unexplained_cents), (14_750, 16_000, -1_250, 0));
    assert_eq!(ar.accounts.iter().map(|a| a.balance_cents).sum::<i64>(), 14_750);
    assert_eq!(ar.differences.len(), 1, "{:?}", ar.differences);
    let found = &ar.differences[0];
    assert_eq!((found.journal_entry_id, found.ledger_cents, found.subledger_cents, found.difference_cents), (to_ar, -1_250, 0, -1_250));
    assert_eq!((found.source_type.as_str(), found.memo.as_deref()), ("JOURNAL", Some("Customer deposit booked by hand")));

    let ap = section(&result, "PAYABLE");
    assert_eq!((ap.ledger_cents, ap.subledger_cents, ap.difference_cents, ap.unexplained_cents), (3_200, 2_500, 700, 0));
    assert_eq!(ap.differences.len(), 1, "{:?}", ap.differences);
    assert_eq!((ap.differences[0].journal_entry_id, ap.differences[0].difference_cents), (to_ap, 700));

    // The listed transactions add up to each section's difference.
    for s in &result.sections {
        assert_eq!(s.differences.iter().map(|x| x.difference_cents).sum::<i64>() + s.unexplained_cents, s.difference_cents, "{}", s.kind);
    }
    // Before the entries were dated, the books agree.
    assert!(tie_out(&pool, d("2026-02-28")).await.unwrap().ties_out);
    // The check only reads: it posted nothing.
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM journal_lines").fetch_one(&pool).await.unwrap(), lines_seeded);
}

#[tokio::test]
async fn a_voided_invoice_and_its_reversal_are_not_listed() {
    let pool = test_pool().await;
    let services = account(&pool, "4100").await;
    let invoice: crate::invoices::InvoiceInput = serde_json::from_value(serde_json::json!({
        "customerName": "Acme", "issueDate": "2026-01-05", "dueDate": "2026-02-04",
        "lines": [{ "description": "Work", "quantityE4": 10_000, "rateCents": 30_000, "incomeAccountId": services }]
    }))
    .unwrap();
    let invoice = crate::invoices::create_and_post_invoice(&pool, invoice).await.unwrap().id;
    let entry: i64 = sqlx::query_scalar("SELECT journal_entry_id FROM invoices WHERE id = ?1").bind(invoice).fetch_one(&pool).await.unwrap();
    crate::ledger::void_transaction(&pool, entry).await.unwrap();
    let result = tie_out(&pool, d("2026-12-31")).await.unwrap();
    assert!(result.ties_out, "{result:?}");
    assert!(section(&result, "RECEIVABLE").differences.is_empty());
}

#[tokio::test]
async fn an_inventory_difference_is_listed_with_its_account() {
    let pool = test_pool().await;
    let (checking, obe) = (account(&pool, "1010").await, control(&pool, "EQUITY").await);
    let widget: i64 = sqlx::query_scalar("INSERT INTO products_services (name, rate_cents, income_account_id) VALUES ('Widget', 900, ?1) RETURNING id")
        .bind(account(&pool, "4000").await)
        .fetch_one(&pool)
        .await
        .unwrap();
    let item =
        crate::inventory::track_product(&pool, &crate::inventory::TrackInput { product_id: widget, sku: None, asset_account_id: None, cogs_account_id: None })
            .await
            .unwrap();
    crate::inventory::adjust(
        &pool,
        &crate::inventory::AdjustInput {
            item_id: item.id,
            date: d("2026-01-10"),
            qty_change_e4: 100_000,
            total_cost_cents: Some(5_000),
            offset_account_id: obe,
            memo: None,
        },
    )
    .await
    .unwrap();
    assert!(tie_out(&pool, d("2026-12-31")).await.unwrap().ties_out);

    let asset: i64 = sqlx::query_scalar("SELECT asset_account_id FROM inventory_items WHERE id = ?1").bind(item.id).fetch_one(&pool).await.unwrap();
    let entry = journal(&pool, "2026-02-01", "Freight capitalised by hand", asset, checking, 750).await;
    let result = tie_out(&pool, d("2026-12-31")).await.unwrap();
    let inventory = section(&result, "INVENTORY");
    assert_eq!((inventory.ledger_cents, inventory.subledger_cents, inventory.difference_cents, inventory.unexplained_cents), (5_750, 5_000, 750, 0));
    assert_eq!(inventory.differences.len(), 1);
    assert_eq!((inventory.differences[0].journal_entry_id, inventory.differences[0].difference_cents), (entry, 750));
    assert!(inventory.differences[0].account_name.is_some());
}

/// The seeded test companies use every kind of document the app posts (discounts, bounced checks,
/// refunds, foreign currency, write-offs). Whatever they hold, the transactions the check lists
/// must add up to the difference it reports, with nothing left unexplained.
#[tokio::test]
async fn the_seeded_test_companies_leave_nothing_unexplained() {
    let dir = std::env::temp_dir().join(format!("localbooks-tie-out-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    crate::audit_chain::install_test_anchor_store(dir.join("anchors.json"));
    for name in ["edge", "five"] {
        let path = dir.join(format!("{name}.localbooks"));
        if name == "edge" {
            crate::test_companies::edge_cases(&path).await;
        } else {
            crate::test_companies::five_years(&path).await;
        }
        let pool = crate::db::open(&path).await.unwrap();
        let last: NaiveDate = sqlx::query_scalar("SELECT MAX(entry_date) FROM journal_entries").fetch_one(&pool).await.unwrap();
        for as_of in [last, d("2024-12-31"), d("2023-06-30")] {
            let result = tie_out(&pool, as_of).await.unwrap();
            for s in &result.sections {
                assert_eq!(s.unexplained_cents, 0, "{name} {as_of} {}: {s:?}", s.kind);
                assert_eq!(s.differences.iter().map(|x| x.difference_cents).sum::<i64>(), s.difference_cents, "{name} {as_of} {}", s.kind);
            }
            eprintln!(
                "{name} {as_of}: {:?}",
                result.sections.iter().map(|s| (s.kind, s.ledger_cents, s.subledger_cents, s.differences.len())).collect::<Vec<_>>()
            );
        }
        crate::db::close_pool(&pool).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn stray_entries_that_cancel_are_still_reported() {
    let pool = test_pool().await;
    everyday_documents(&pool).await;
    let (checking, receivable) = (account(&pool, "1010").await, control(&pool, "ACCOUNTS_RECEIVABLE").await);
    let up = journal(&pool, "2026-03-01", "Booked to A/R by hand", receivable, checking, 500).await;
    let down = journal(&pool, "2026-03-05", "Taken back out by hand", checking, receivable, 500).await;
    let result = tie_out(&pool, d("2026-12-31")).await.unwrap();
    let ar = section(&result, "RECEIVABLE");
    assert_eq!((ar.difference_cents, ar.unexplained_cents), (0, 0), "the totals agree");
    assert_eq!(ar.differences.iter().map(|x| (x.journal_entry_id, x.difference_cents)).collect::<Vec<_>>(), vec![(up, 500), (down, -500)]);
    assert!(!ar.agrees && !result.ties_out, "but two transactions have no document behind them");
    assert!(section(&result, "PAYABLE").agrees);
    // Between the two, the total is off as well.
    assert_eq!(section(&tie_out(&pool, d("2026-03-02")).await.unwrap(), "RECEIVABLE").difference_cents, 500);
}

#[tokio::test]
async fn a_currency_revaluation_is_named_not_treated_as_a_mistake() {
    let pool = test_pool().await;
    let (receivable, gain) = (control(&pool, "ACCOUNTS_RECEIVABLE").await, account(&pool, "4100").await);
    // What Currency Revaluation posts: the adjustment on the date and its reversal the next day.
    let adjustment = journal(&pool, "2026-12-31", "Currency revaluation", receivable, gain, 1_200).await;
    let reversal = journal(&pool, "2027-01-01", "Reverse currency revaluation", gain, receivable, 1_200).await;
    sqlx::query("INSERT INTO fx_revaluations (as_of, rates, net_change_cents, journal_entry_id, reversal_entry_id) VALUES ('2026-12-31', '{\"EUR\": 1100000}', 1200, ?1, ?2)")
        .bind(adjustment)
        .bind(reversal)
        .execute(&pool)
        .await
        .unwrap();
    let on_the_date = tie_out(&pool, d("2026-12-31")).await.unwrap();
    let ar = section(&on_the_date, "RECEIVABLE");
    assert_eq!(ar.difference_cents, 1_200);
    assert_eq!(ar.differences.iter().map(|x| (x.journal_entry_id, x.note)).collect::<Vec<_>>(), vec![(adjustment, Some("REVALUATION"))]);
    // A hand-made journal entry beside it carries no note.
    let stray = journal(&pool, "2026-12-31", "By hand", receivable, gain, 300).await;
    let both = tie_out(&pool, d("2026-12-31")).await.unwrap();
    assert_eq!(section(&both, "RECEIVABLE").differences.iter().find(|x| x.journal_entry_id == stray).unwrap().note, None);
}
