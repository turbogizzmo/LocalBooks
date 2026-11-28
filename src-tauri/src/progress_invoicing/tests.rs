use super::*;
use crate::db::test_pool;
use crate::estimates::{convert_to_invoice, create_estimate, set_estimate_status, EstimateInput};
use crate::sales::SalesLineInput;

async fn account_id(pool: &SqlitePool, number: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_number = ?1").bind(number).fetch_one(pool).await.unwrap()
}

fn d(day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 10, day).unwrap()
}

async fn ar_balance(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT balance_cents FROM v_account_balances WHERE account_id = ?1").bind(account_id(pool, "1200").await).fetch_one(pool).await.unwrap()
}

/// A job quoted as three lines: 1 × 10,000.00, 8 × 125.00 and 3 × 33.33. Total 11,099.99.
async fn estimate(pool: &SqlitePool) -> i64 {
    let services = account_id(pool, "4100").await;
    let line = |description: &str, quantity_e4: i64, rate: i64| SalesLineInput {
        product_service_id: None,
        description: description.into(),
        quantity_e4,
        rate_cents: Cents(rate),
        income_account_id: services,
        class_id: None,
        is_taxable: false,
        service_date: None,
    };
    create_estimate(
        pool,
        EstimateInput {
            estimate_number: None,
            customer_name: "Initech".into(),
            estimate_date: d(1),
            expiration_date: None,
            memo: None,
            lines: vec![line("Kitchen remodel", 10_000, 1_000_000), line("Site visits", 80_000, 12_500), line("Fixtures", 30_000, 3_333)],
            tax_rate_id: None,
            discount_cents: Cents::ZERO,
            details: Default::default(),
        },
    )
    .await
    .unwrap()
    .id
}

fn percent(day: u32, ppm: i64) -> ProgressInvoiceInput {
    ProgressInvoiceInput { issue_date: d(day), due_date: d(day + 10), percent_ppm: Some(ppm), takes: Vec::new() }
}

fn by_line(day: u32, takes: &[(i64, i64)]) -> ProgressInvoiceInput {
    ProgressInvoiceInput {
        issue_date: d(day),
        due_date: d(day + 10),
        percent_ppm: None,
        takes: takes.iter().map(|&(estimate_line_id, quantity_e4)| LineTake { estimate_line_id, quantity_e4 }).collect(),
    }
}

async fn state(pool: &SqlitePool, estimate_id: i64) -> (String, String) {
    let e = crate::estimates::list_estimates(pool).await.unwrap().into_iter().find(|e| e.id == estimate_id).unwrap();
    (e.status, e.progress)
}

#[tokio::test]
async fn an_estimate_is_invoiced_by_percentage_until_nothing_is_left() {
    let pool = test_pool().await;
    let id = estimate(&pool).await;
    let start = progress(&pool, id).await.unwrap();
    assert_eq!((start.subtotal_cents, start.invoiced_cents, start.remaining_cents), (Cents(1_109_999), Cents::ZERO, Cents(1_109_999)));
    assert_eq!(state(&pool, id).await, ("PENDING".into(), "NONE".into()));

    // 30%: 0.3 × 10,000.00, 2.4 × 125.00 and 0.9 × 33.33 (29.997 rounds to 30.00).
    let first = create_progress_invoice(&pool, id, &percent(5, 300_000)).await.unwrap();
    assert_eq!(first.total_cents, Cents(300_000 + 30_000 + 3_000));
    assert_eq!(ar_balance(&pool).await, 333_000, "the invoice posted through the ledger");
    let after = progress(&pool, id).await.unwrap();
    assert_eq!(after.invoiced_cents, Cents(333_000));
    assert_eq!(
        after.lines.iter().map(|l| (l.invoiced_qty_e4, l.remaining_qty_e4)).collect::<Vec<_>>(),
        vec![(3_000, 7_000), (24_000, 56_000), (9_000, 21_000)]
    );
    assert_eq!(after.remaining_cents, Cents(700_000 + 70_000 + 6_999));
    assert_eq!(after.invoices.len(), 1);
    assert_eq!(state(&pool, id).await, ("PENDING".into(), "PARTLY".into()));

    // Another 50% of the estimate, then 100%, which takes only what is left.
    let second = create_progress_invoice(&pool, id, &percent(12, 500_000)).await.unwrap();
    assert_eq!(second.total_cents, Cents(500_000 + 50_000 + 5_000));
    let last = create_progress_invoice(&pool, id, &percent(20, 1_000_000)).await.unwrap();
    assert_eq!(last.total_cents, Cents(200_000 + 20_000 + 2_000));
    let done = progress(&pool, id).await.unwrap();
    assert!(done.lines.iter().all(|l| l.remaining_qty_e4 == 0 && l.invoiced_qty_e4 == l.quantity_e4), "{:?}", done.lines);
    assert_eq!(done.remaining_cents, Cents::ZERO);
    assert_eq!(done.invoices.len(), 3);
    // Quantities add up exactly; the fixtures' three parts (30.00 + 50.00 + 20.00) are a cent over
    // the estimate's 99.99, which is the rounding the design note describes.
    assert_eq!(done.invoiced_cents, Cents(1_110_000));
    assert_eq!(ar_balance(&pool).await, 1_110_000);
    assert_eq!(state(&pool, id).await, ("PENDING".into(), "FULLY".into()));
    assert!(create_progress_invoice(&pool, id, &percent(21, 100_000)).await.unwrap_err().starts_with("EST_PROGRESS_NOTHING"));
    assert!(create_progress_invoice(&pool, id, &percent(21, 0)).await.unwrap_err().starts_with("EST_PROGRESS_PERCENT"));
}

#[tokio::test]
async fn lines_are_invoiced_by_quantity_and_cannot_be_over_billed() {
    let pool = test_pool().await;
    let id = estimate(&pool).await;
    let lines = progress(&pool, id).await.unwrap().lines;
    let (kitchen, visits, fixtures) = (lines[0].estimate_line_id, lines[1].estimate_line_id, lines[2].estimate_line_id);

    // All the site visits and one fixture now; the kitchen later.
    let first = create_progress_invoice(&pool, id, &by_line(5, &[(visits, 80_000), (fixtures, 10_000)])).await.unwrap();
    assert_eq!((first.total_cents, first.item_count), (Cents(100_000 + 3_333), 2));
    let after = progress(&pool, id).await.unwrap();
    assert_eq!(after.lines.iter().map(|l| l.remaining_qty_e4).collect::<Vec<_>>(), vec![10_000, 0, 20_000]);

    let over = create_progress_invoice(&pool, id, &by_line(6, &[(fixtures, 30_000)])).await.unwrap_err();
    assert!(over.starts_with("EST_OVER_INVOICED") && over.contains("has 2 left to invoice, not 3"), "{over}");
    assert!(create_progress_invoice(&pool, id, &by_line(6, &[(visits, 10_000)])).await.unwrap_err().starts_with("EST_OVER_INVOICED"));
    assert!(create_progress_invoice(&pool, id, &by_line(6, &[(kitchen, 0)])).await.unwrap_err().starts_with("EST_PROGRESS_BAD_QUANTITY"));
    assert!(create_progress_invoice(&pool, id, &by_line(6, &[(kitchen, 5_000), (kitchen, 5_000)])).await.unwrap_err().starts_with("EST_PROGRESS_BAD_LINE"));
    assert!(create_progress_invoice(&pool, id, &by_line(6, &[(9_999_999, 5_000)])).await.unwrap_err().starts_with("EST_PROGRESS_BAD_LINE"));
    let mut both = by_line(6, &[(kitchen, 5_000)]);
    both.percent_ppm = Some(100_000);
    assert!(create_progress_invoice(&pool, id, &both).await.unwrap_err().starts_with("EST_PROGRESS_HOW"));
    assert_eq!(ar_balance(&pool).await, 103_333, "a refused progress invoice posts nothing");

    // The schema refuses over-billing too, whatever the caller checked.
    let invoice: i64 = sqlx::query_scalar("SELECT id FROM invoices LIMIT 1").fetch_one(&pool).await.unwrap();
    let forced = sqlx::query("INSERT INTO estimate_progress (estimate_line_id, invoice_id, quantity_e4, amount_cents) VALUES (?1, ?2, 20000, 250000)")
        .bind(kitchen)
        .bind(invoice)
        .execute(&pool)
        .await
        .unwrap_err()
        .to_string();
    assert!(forced.contains("EST_OVER_INVOICED"), "{forced}");
    assert!(sqlx::query("UPDATE estimate_progress SET quantity_e4 = 1").execute(&pool).await.unwrap_err().to_string().contains("EST_PROGRESS_IMMUTABLE"));

    create_progress_invoice(&pool, id, &by_line(9, &[(kitchen, 10_000), (fixtures, 20_000)])).await.unwrap();
    assert_eq!(state(&pool, id).await.1, "FULLY");
    assert_eq!(progress(&pool, id).await.unwrap().invoiced_cents, Cents(1_109_999), "whole quantities bill the estimate's own amounts");
}

#[tokio::test]
async fn voiding_gives_the_part_back_and_an_edit_keeps_matching_lines() {
    let pool = test_pool().await;
    let id = estimate(&pool).await;
    let first = create_progress_invoice(&pool, id, &percent(5, 500_000)).await.unwrap();
    assert_eq!(progress(&pool, id).await.unwrap().lines[0].remaining_qty_e4, 5_000);

    // Void: the part is the estimate's again, with no row rewritten.
    crate::ledger::void_transaction(&pool, first.journal_entry_id.unwrap()).await.unwrap();
    let reopened = progress(&pool, id).await.unwrap();
    assert_eq!((reopened.invoiced_cents, reopened.remaining_cents, reopened.invoices.len()), (Cents::ZERO, Cents(1_109_999), 0));
    assert_eq!(state(&pool, id).await.1, "NONE");
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM estimate_progress").fetch_one(&pool).await.unwrap(), 3);

    // Edit: the invoice is replaced; lines it still bills stay linked, at the edited quantity.
    let second = create_progress_invoice(&pool, id, &percent(8, 500_000)).await.unwrap();
    let services = account_id(&pool, "4100").await;
    let line = |description: &str, quantity_e4: i64, rate: i64| InvoiceLineInput {
        description: description.into(),
        quantity_e4,
        rate_cents: Cents(rate),
        income_account_id: services,
        product_service_id: None,
        class_id: None,
        is_taxable: false,
        service_date: None,
    };
    let edited = InvoiceInput {
        invoice_number: None,
        customer_name: "Initech".into(),
        issue_date: d(8),
        due_date: d(18),
        // The kitchen part cut from 0.5 to 0.4, the site visits kept, the fixtures line reworded.
        lines: vec![line("Kitchen remodel", 4_000, 1_000_000), line("Site visits", 40_000, 12_500), line("Fixtures and fittings", 15_000, 3_333)],
        currency: None,
        tax_rate_id: None,
        discount_cents: Cents::ZERO,
        details: Default::default(),
    };
    let new_id = crate::edits::replace_invoice(&pool, second.id, edited).await.unwrap();
    let after = progress(&pool, id).await.unwrap();
    assert_eq!(after.invoices.len(), 1);
    assert_eq!(after.invoices[0].invoice_id, new_id);
    assert_eq!(after.lines.iter().map(|l| l.invoiced_qty_e4).collect::<Vec<_>>(), vec![4_000, 40_000, 0], "the reworded line went back to the estimate");
    assert_eq!(after.invoiced_cents, Cents(400_000 + 50_000));
    assert_eq!(state(&pool, id).await.1, "PARTLY");
}

#[tokio::test]
async fn whole_conversion_and_progress_do_not_mix() {
    let pool = test_pool().await;
    let id = estimate(&pool).await;
    let part = create_progress_invoice(&pool, id, &percent(5, 250_000)).await.unwrap();
    assert!(convert_to_invoice(&pool, id, d(6), d(30)).await.unwrap_err().starts_with("EST_PROGRESS"));
    assert!(set_estimate_status(&pool, id, "REJECTED").await.unwrap_err().starts_with("EST_PROGRESS"));
    assert!(crate::sales_orders::create_from_estimate(&pool, id, d(6)).await.unwrap_err().starts_with("EST_PROGRESS"));
    // The trigger holds the same line for a caller that skips the checks.
    let forced = sqlx::query("UPDATE estimates SET status = 'REJECTED' WHERE id = ?1").bind(id).execute(&pool).await.unwrap_err().to_string();
    assert!(forced.contains("EST_PROGRESS"), "{forced}");

    // With the part voided, the estimate converts whole as before, and is then closed to progress.
    crate::ledger::void_transaction(&pool, part.journal_entry_id.unwrap()).await.unwrap();
    assert_eq!(convert_to_invoice(&pool, id, d(7), d(30)).await.unwrap().status, "CONVERTED");
    assert!(create_progress_invoice(&pool, id, &percent(8, 100_000)).await.unwrap_err().starts_with("EST_CONVERTED"));
    assert!(progress(&pool, id).await.unwrap().blocked.unwrap().starts_with("EST_CONVERTED"));

    // A rejected estimate, and one with a discount, are refused with the reason.
    let rejected = estimate(&pool).await;
    set_estimate_status(&pool, rejected, "REJECTED").await.unwrap();
    assert!(create_progress_invoice(&pool, rejected, &percent(8, 100_000)).await.unwrap_err().starts_with("EST_REJECTED"));
    let services = account_id(&pool, "4100").await;
    let discounted = create_estimate(
        &pool,
        EstimateInput {
            estimate_number: None,
            customer_name: "Initech".into(),
            estimate_date: d(1),
            expiration_date: None,
            memo: None,
            lines: vec![SalesLineInput {
                product_service_id: None,
                description: "Design".into(),
                quantity_e4: 10_000,
                rate_cents: Cents(50_000),
                income_account_id: services,
                class_id: None,
                is_taxable: false,
                service_date: None,
            }],
            tax_rate_id: None,
            discount_cents: Cents(5_000),
            details: Default::default(),
        },
    )
    .await
    .unwrap();
    assert!(create_progress_invoice(&pool, discounted.id, &percent(8, 100_000)).await.unwrap_err().starts_with("EST_PROGRESS_DISCOUNT"));
}

/// A share that doesn't divide evenly never strands a sliver too small to bill.
#[tokio::test]
async fn thirds_of_a_line_finish_the_estimate() {
    let pool = test_pool().await;
    let services = account_id(&pool, "4100").await;
    let line = |description: &str, rate: i64| SalesLineInput {
        product_service_id: None,
        description: description.into(),
        quantity_e4: 10_000,
        rate_cents: Cents(rate),
        income_account_id: services,
        class_id: None,
        is_taxable: false,
        service_date: None,
    };
    let id = create_estimate(
        &pool,
        EstimateInput {
            estimate_number: None,
            customer_name: "Initech".into(),
            estimate_date: d(1),
            expiration_date: None,
            memo: None,
            lines: vec![line("Survey", 2_000), line("Build", 900_000)],
            tax_rate_id: None,
            discount_cents: Cents::ZERO,
            details: Default::default(),
        },
    )
    .await
    .unwrap()
    .id;
    // 33.3333% three times: 0.3333 + 0.3333, then the last takes 0.3334 (the 0.0001 with it).
    for day in [3, 4, 5] {
        create_progress_invoice(&pool, id, &percent(day, 333_333)).await.unwrap();
    }
    // The 20.00 line is finished: its last part took the 0.0001 that would bill nothing alone.
    // The 9,000.00 line has 0.0001 left, worth 0.90, which is real money and stays to invoice.
    let nearly = progress(&pool, id).await.unwrap();
    assert_eq!(
        nearly.lines.iter().map(|l| (l.remaining_qty_e4, l.remaining_cents)).collect::<Vec<_>>(),
        vec![(0, Cents::ZERO), (1, Cents(90))],
        "{:?}",
        nearly.lines
    );
    assert_eq!(state(&pool, id).await.1, "PARTLY");
    let last = create_progress_invoice(&pool, id, &percent(6, 1_000_000)).await.unwrap();
    assert_eq!((last.total_cents, last.item_count), (Cents(90), 1));
    let done = progress(&pool, id).await.unwrap();
    assert_eq!(done.lines.iter().map(|l| l.remaining_qty_e4).collect::<Vec<_>>(), vec![0, 0]);
    assert_eq!(state(&pool, id).await.1, "FULLY");
    assert_eq!(done.invoiced_cents, Cents(2_001 + 900_000), "6.67 three times for the 20.00 line; the 9,000.00 line to the cent");

    // By line, a sliver worth nothing can be left; the estimate still counts as fully invoiced.
    let other = estimate(&pool).await;
    let lines = progress(&pool, other).await.unwrap().lines;
    let takes: Vec<(i64, i64)> = lines.iter().map(|l| (l.estimate_line_id, l.quantity_e4 - if l.rate_cents == Cents(3_333) { 1 } else { 0 })).collect();
    create_progress_invoice(&pool, other, &by_line(6, &takes)).await.unwrap();
    assert_eq!(progress(&pool, other).await.unwrap().lines[2].remaining_qty_e4, 1);
    assert_eq!(state(&pool, other).await.1, "FULLY");
    assert!(create_progress_invoice(&pool, other, &percent(7, 1_000_000)).await.unwrap_err().starts_with("EST_PROGRESS_NOTHING"));

    // The invoice the warnings are checked against is the one that posts.
    let third = estimate(&pool).await;
    let planned = invoice_input(&pool, third, &percent(8, 500_000)).await.unwrap();
    assert_eq!(planned.lines.iter().map(|l| l.quantity_e4).collect::<Vec<_>>(), vec![5_000, 40_000, 15_000]);
    assert_eq!(planned.customer_name, "Initech");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM estimate_progress p JOIN estimate_lines l ON l.id = p.estimate_line_id WHERE l.estimate_id = ?1")
            .bind(third)
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}
