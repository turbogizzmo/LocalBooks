use super::*;
use crate::db::test_pool;
use crate::invoices;
use crate::ledger::{post_journal_entry, JournalEntry, JournalLine};

async fn account(pool: &SqlitePool, number: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM chart_of_accounts WHERE account_number = ?1").bind(number).fetch_one(pool).await.unwrap()
}

async fn post(pool: &SqlitePool, date: &str, debit: i64, credit: i64, cents: i64) {
    post_journal_entry(
        pool,
        JournalEntry {
            id: None,
            date: date.parse().unwrap(),
            description: String::new(),
            lines: vec![JournalLine::debit(debit, cents), JournalLine::credit(credit, cents)],
            currency: None,
        },
    )
    .await
    .unwrap();
}

async fn call(pool: &SqlitePool, id: i64, method: &str, params: Value) -> Value {
    handle_message(pool, json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).await.unwrap()
}

#[tokio::test]
async fn speaks_mcp_lifecycle_and_lists_read_only_tools() {
    let pool = test_pool().await;
    let init =
        call(&pool, 1, "initialize", json!({ "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } })).await;
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26", "a supported version is echoed");
    assert_eq!(init["result"]["serverInfo"]["name"], "localbooks");
    let init = call(&pool, 2, "initialize", json!({ "protocolVersion": "1999-01-01" })).await;
    assert_eq!(init["result"]["protocolVersion"], PROTOCOL_VERSIONS[0], "an unknown version gets our latest");

    assert!(handle_message(&pool, json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await.is_none());
    assert!(handle_message(&pool, json!({ "jsonrpc": "2.0", "id": 9, "result": {} })).await.is_none(), "client responses get no body");
    assert_eq!(call(&pool, 3, "ping", json!({})).await["result"], json!({}));

    let tools = call(&pool, 4, "tools/list", json!({})).await;
    let tools = tools["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["get_trial_balance", "get_profit_and_loss_summary", "get_overdue_aging_metrics"]);
    assert!(tools.iter().all(|t| t["annotations"]["readOnlyHint"] == true && t["inputSchema"]["type"] == "object"));
    assert!(tools.iter().all(|t| t["outputSchema"]["type"] == "object"), "every tool declares what it returns");

    assert_eq!(call(&pool, 5, "resources/list", json!({})).await["error"]["code"], -32601);
    assert_eq!(call(&pool, 6, "tools/call", json!({ "name": "post_journal_entry", "arguments": {} })).await["error"]["code"], -32602);
    assert_eq!(handle_message(&pool, json!([{ "jsonrpc": "2.0", "id": 1, "method": "ping" }])).await.unwrap()["error"]["code"], -32600);
    assert_eq!(handle_message(&pool, json!({ "id": 1, "method": "ping" })).await.unwrap()["error"]["code"], -32600);

    let bad = call(&pool, 7, "tools/call", json!({ "name": "get_trial_balance", "arguments": { "asOf": "yesterday" } })).await;
    assert_eq!(bad["result"]["isError"], true, "bad arguments are a tool error the model can read");
}

#[tokio::test]
async fn tools_report_the_books_without_changing_them() {
    let pool = test_pool().await;
    let (checking, services, rent, owner) =
        (account(&pool, "1010").await, account(&pool, "4100").await, account(&pool, "6100").await, account(&pool, "3000").await);
    post(&pool, "2026-01-02", checking, owner, 1_000_000).await;
    post(&pool, "2026-03-10", checking, services, 250_000).await;
    post(&pool, "2026-03-15", rent, checking, 120_000).await;
    post(&pool, "2026-12-01", checking, services, 99_999).await; // after the as-of date below
    let before: (i64, i64) =
        sqlx::query_as("SELECT (SELECT COUNT(*) FROM journal_entries), (SELECT COUNT(*) FROM ledger_audit_log)").fetch_one(&pool).await.unwrap();

    let tb = call(&pool, 1, "tools/call", json!({ "name": "get_trial_balance", "arguments": { "asOf": "2026-06-30" } })).await;
    let tb = &tb["result"]["structuredContent"];
    assert_eq!(tb["balanced"], true);
    assert_eq!(tb["totalDebitCents"], 1_000_000 + 250_000 - 120_000 + 120_000);
    let checking_row = tb["accounts"].as_array().unwrap().iter().find(|a| a["accountNumber"] == "1010").unwrap();
    assert_eq!(checking_row["debitCents"], 1_130_000, "December activity is excluded");

    let pl =
        call(&pool, 2, "tools/call", json!({ "name": "get_profit_and_loss_summary", "arguments": { "startDate": "2026-01-01", "endDate": "2026-06-30" } }))
            .await;
    let pl = &pl["result"]["structuredContent"];
    assert_eq!(pl["totalRevenueCents"], 250_000);
    assert_eq!(pl["netIncomeCents"], 130_000);
    let reversed =
        call(&pool, 3, "tools/call", json!({ "name": "get_profit_and_loss_summary", "arguments": { "startDate": "2026-06-30", "endDate": "2026-01-01" } }))
            .await;
    assert_eq!(reversed["result"]["isError"], true);

    // Two open invoices: one 45 days overdue, one not yet due.
    let mk = |customer: &str, due: &str, cents: i64| {
        let pool = pool.clone();
        let input: invoices::InvoiceInput = serde_json::from_value(json!({
            "customerName": customer, "issueDate": "2026-04-01", "dueDate": due,
            "lines": [{ "description": "Work", "quantityE4": 10_000, "rateCents": cents, "incomeAccountId": services }]
        }))
        .unwrap();
        async move { invoices::create_and_post_invoice(&pool, input).await.unwrap().invoice_number }
    };
    let late = mk("Slow Payer", "2026-05-16", 40_000).await;
    mk("Prompt Payer", "2026-07-31", 60_000).await;
    let aging = call(&pool, 4, "tools/call", json!({ "name": "get_overdue_aging_metrics", "arguments": { "asOf": "2026-06-30" } })).await;
    let text = aging["result"]["content"][0]["text"].as_str().unwrap().to_string();
    let aging = &aging["result"]["structuredContent"];
    assert_eq!(aging["totalOpenCents"], 100_000);
    assert_eq!(aging["overdueCents"], 40_000);
    assert_eq!(aging["overdueShareBasisPoints"], 4_000);
    assert_eq!(aging["mostOverdue"][0]["invoiceNumber"], late);
    assert_eq!(aging["mostOverdue"][0]["customer"], "Slow Payer");
    assert_eq!(aging["mostOverdue"].as_array().unwrap().len(), 1, "invoices not yet due are not overdue");
    assert_eq!(aging["mostOverdue"][0]["daysOverdue"], 45);
    assert!(text.contains("40.00%"), "{text}");
    assert!(text.contains("400.00 overdue on 1 invoice ("), "one invoice, not \"1 invoices\": {text}");
    assert_eq!((&aging["ledgerReceivableCents"], &aging["agreesWithLedger"]), (&json!(100_000), &json!(true)));

    let after: (i64, i64) =
        sqlx::query_as("SELECT (SELECT COUNT(*) FROM journal_entries), (SELECT COUNT(*) FROM ledger_audit_log)").fetch_one(&pool).await.unwrap();
    assert_eq!(after.0, before.0 + 2, "only the two invoices this test created were posted");
    assert_eq!(after.1, before.1 + 2);
}

async fn send(addr: SocketAddr, raw: String) -> (u16, String, String) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).await.unwrap();
    let status: u16 = out[9..12].parse().unwrap();
    let (head, body) = out.split_once("\r\n\r\n").unwrap();
    (status, head.to_string(), body.to_string())
}

fn post_raw(port: u16, token: Option<&str>, extra: &str, body: &str) -> String {
    let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth}Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n{extra}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test]
async fn http_transport_admits_only_authorized_local_clients() {
    let pool = test_pool().await;
    let source_pool = pool.clone();
    let pools: PoolSource = Arc::new(move || {
        let pool = source_pool.clone();
        Box::pin(async move { pool })
    });
    let token = new_token();
    assert_eq!(token.len(), 64);
    assert_ne!(token, new_token());
    assert!(start(0, "short".into(), pools.clone()).await.is_err());

    let server = start(0, token.clone(), pools).await.unwrap();
    let addr = server.addr;
    assert!(addr.ip().is_loopback());
    let port = addr.port();
    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#;

    let (status, _, body) = send(addr, post_raw(port, Some(&token), "", init)).await;
    assert_eq!(status, 200);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["result"]["protocolVersion"], "2025-06-18");

    let (status, head, _) = send(addr, post_raw(port, None, "", init)).await;
    assert_eq!(status, 401);
    assert!(head.contains("WWW-Authenticate: Bearer"));
    assert_eq!(send(addr, post_raw(port, Some("0".repeat(64).as_str()), "", init)).await.0, 401);
    let lower_case = post_raw(port, Some(&token), "", init).replace("Authorization: Bearer ", "authorization: bearer ");
    assert_eq!(send(addr, lower_case).await.0, 200, "the scheme name is matched ignoring case");
    let basic = post_raw(port, Some(&token), "", init).replace("Authorization: Bearer ", "Authorization: Basic ");
    assert_eq!(send(addr, basic).await.0, 401, "another scheme with the right token is refused");
    assert_eq!(send(addr, post_raw(port, Some(&token), "Origin: https://evil.example\r\n", init)).await.0, 403, "web pages are refused");
    let rebound = post_raw(port, Some(&token), "", init).replace(&format!("Host: 127.0.0.1:{port}"), "Host: attacker.example");
    assert_eq!(send(addr, rebound).await.0, 403, "DNS-rebinding hosts are refused");
    assert_eq!(send(addr, post_raw(port, Some(&token), "", init).replace("POST /mcp", "POST /other")).await.0, 404);
    assert_eq!(send(addr, format!("GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")).await.0, 405);
    assert_eq!(send(addr, post_raw(port, Some(&token), "", init).replace("Content-Type: application/json", "Content-Type: text/plain")).await.0, 415);
    assert_eq!(send(addr, post_raw(port, Some(&token), "MCP-Protocol-Version: 1999-01-01\r\n", init)).await.0, 400);
    let (status, _, body) = send(addr, post_raw(port, Some(&token), "", "{not json")).await;
    assert_eq!((status, serde_json::from_str::<Value>(&body).unwrap()["error"]["code"].as_i64()), (400, Some(-32700)));
    let (status, _, body) =
        send(addr, post_raw(port, Some(&token), "MCP-Protocol-Version: 2025-06-18\r\n", r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)).await;
    assert_eq!((status, body.as_str()), (202, ""));

    let call = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_trial_balance","arguments":{}}}"#;
    let (status, _, body) = send(addr, post_raw(port, Some(&token), "", call)).await;
    assert_eq!(status, 200);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["result"]["structuredContent"]["balanced"], true);

    server.stop().await;
    assert!(TcpStream::connect(addr).await.is_err(), "stopping closes the port");
}

#[test]
fn settings_round_trip_through_mcp_json() {
    let dir = std::env::temp_dir().join(format!("localbooks-mcp-{}", std::process::id()));
    assert_eq!(read_config(&dir), McpConfig::default(), "missing settings mean off");
    let config = McpConfig { enabled: true, token: Some(new_token()) };
    write_config(&dir, &config).unwrap();
    assert_eq!(read_config(&dir), config);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(CONFIG_FILE);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600, "only the owner can read the token");
        // A file left world-readable by an older version is tightened when it is read.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(read_config(&dir), config);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(tokens_match("abc", "abc") && !tokens_match("abc", "abd") && !tokens_match("abc", "abcd"));
}

async fn aging(pool: &SqlitePool, as_of: &str) -> (Value, String) {
    let reply = call(pool, 1, "tools/call", json!({ "name": "get_overdue_aging_metrics", "arguments": { "asOf": as_of } })).await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    (reply["result"]["structuredContent"].clone(), reply["result"]["content"][0]["text"].as_str().unwrap().to_string())
}

fn bucket(aging: &Value, key: &str) -> (i64, i64) {
    let b = aging["buckets"].as_array().unwrap().iter().find(|b| b["bucket"] == key).unwrap();
    (b["invoiceCount"].as_i64().unwrap(), b["amountCents"].as_i64().unwrap())
}

/// Issues #472, #473 and #474: aging is as of the date asked for, credit is shown beside the
/// invoices instead of inside the buckets, and a difference from the ledger is reported.
#[tokio::test]
async fn aging_is_as_of_the_date_with_credit_and_the_ledger_beside_it() {
    let pool = test_pool().await;
    let (checking, services, receivable) = (account(&pool, "1010").await, account(&pool, "4100").await, account(&pool, "1200").await);
    let invoice = |customer: &'static str, issued: &'static str, due: &'static str, cents: i64| {
        let pool = pool.clone();
        async move {
            let input: invoices::InvoiceInput = serde_json::from_value(json!({
                "customerName": customer, "issueDate": issued, "dueDate": due,
                "lines": [{ "description": "Work", "quantityE4": 10_000, "rateCents": cents, "incomeAccountId": services }]
            }))
            .unwrap();
            invoices::create_and_post_invoice(&pool, input).await.unwrap()
        }
    };
    let old = invoice("Old Debt", "2021-05-20", "2021-06-19", 15_000).await;
    let paid_later = invoice("Paid Later", "2021-03-01", "2021-03-31", 50_000).await;
    let payment: invoices::PaymentInput = serde_json::from_value(json!({
        "invoiceId": paid_later.id, "depositAccountId": checking, "paymentDate": "2021-09-15", "amountCents": 50_000, "paymentMethod": "CHECK", "reference": null
    }))
    .unwrap();
    invoices::record_payment(&pool, payment).await.unwrap();
    let recent = invoice("Recent", "2024-12-22", "2025-01-21", 285_500).await;

    // 1 July 2021: the 2024 invoice does not exist yet and the September payment has not arrived.
    let (then, _) = aging(&pool, "2021-07-01").await;
    assert_eq!(bucket(&then, "current"), (0, 0), "an invoice issued in 2024 is not open in 2021");
    assert_eq!(bucket(&then, "days1To30"), (1, 15_000));
    assert_eq!(bucket(&then, "days61Plus"), (1, 50_000), "paid in September, so still open in July");
    assert_eq!((then["totalOpenCents"].as_i64(), then["overdueInvoiceCount"].as_i64()), (Some(65_000), Some(2)));
    assert_eq!(then["mostOverdue"][0]["invoiceNumber"], paid_later.invoice_number, "most days overdue first");
    assert_eq!(then["mostOverdue"][0]["daysOverdue"], 92);
    assert_eq!((&then["ledgerReceivableCents"], &then["agreesWithLedger"]), (&json!(65_000), &json!(true)));
    let in_app = invoices::ar_aging(&pool, "2021-07-01".parse().unwrap()).await.unwrap();
    assert_eq!(in_app.total_cents, Cents(65_000), "the in-app aging is as of the date too");

    // A credit memo nobody has used: beside the invoices, never inside a bucket or a count.
    let credit: crate::credits::CreditMemoInput = serde_json::from_value(json!({
        "customerName": "Old Debt", "creditDate": "2021-04-01", "memo": null,
        "lines": [{ "description": "Returned work", "quantityE4": 10_000, "rateCents": 4_000, "incomeAccountId": services }]
    }))
    .unwrap();
    crate::credits::create_credit_memo(&pool, credit).await.unwrap();
    let (now, text) = aging(&pool, "2026-12-13").await;
    assert_eq!(bucket(&now, "days61Plus"), (2, 300_500));
    let listed: i64 = now["mostOverdue"].as_array().unwrap().iter().map(|i| i["openCents"].as_i64().unwrap()).sum();
    assert_eq!(listed, now["totalOpenCents"].as_i64().unwrap(), "the invoices listed add up to the total");
    assert_eq!((now["unusedCreditCents"].as_i64(), now["netReceivableCents"].as_i64()), (Some(4_000), Some(296_500)));
    assert_eq!(now["mostOverdue"][0]["invoiceNumber"], old.invoice_number);
    assert_eq!(now["mostOverdue"][1]["invoiceNumber"], recent.invoice_number);
    assert_eq!(now["agreesWithLedger"], true);
    assert!(text.contains("3005.00 open on 2 invoices") && text.contains("Unused customer credit 40.00; net receivable 2965.00"), "{text}");
    assert!(!text.contains("differs"), "{text}");

    // A journal entry straight to Accounts Receivable: the ledger no longer matches the invoices.
    post(&pool, "2026-01-05", services, receivable, 15_000).await;
    let (off, text) = aging(&pool, "2026-12-13").await;
    assert_eq!((&off["ledgerReceivableCents"], &off["agreesWithLedger"]), (&json!(281_500), &json!(false)));
    assert_eq!(off["netReceivableCents"], 296_500);
    assert!(text.contains("Accounts Receivable balance is 2815.00, which differs from the net receivable 2965.00"), "{text}");

    // What a tool returns matches the shape it declares.
    let tools = call(&pool, 2, "tools/list", json!({})).await;
    let schema = tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "get_overdue_aging_metrics").unwrap()["outputSchema"].clone();
    for key in schema["required"].as_array().unwrap() {
        assert!(off.get(key.as_str().unwrap()).is_some(), "{key} is declared required");
    }
    for key in off.as_object().unwrap().keys() {
        assert!(schema["properties"].get(key).is_some(), "{key} is returned but not declared");
    }
}

/// The assistant's aging follows the company's aging preference and says so; the in-app summary
/// keeps counting from the due date. Ties on days late are listed in invoice-number order.
#[tokio::test]
async fn aging_follows_the_preference_and_orders_ties_by_number() {
    let pool = test_pool().await;
    let services = account(&pool, "4100").await;
    let mut numbers = Vec::new();
    // Eleven invoices issued and due on the same days, so every one ties on days late.
    for n in 0..11 {
        let input: invoices::InvoiceInput = serde_json::from_value(json!({
            "customerName": format!("Customer {n}"), "issueDate": "2026-03-01", "dueDate": "2026-05-31",
            "lines": [{ "description": "Work", "quantityE4": 10_000, "rateCents": 1_000, "incomeAccountId": services }]
        }))
        .unwrap();
        numbers.push(invoices::create_and_post_invoice(&pool, input).await.unwrap().invoice_number);
    }
    let (by_due, _) = aging(&pool, "2026-06-30").await;
    assert_eq!(by_due["agedFrom"], "dueDate");
    assert_eq!(bucket(&by_due, "days1To30"), (11, 11_000));
    let listed: Vec<i64> = by_due["mostOverdue"].as_array().unwrap().iter().map(|i| i["invoiceNumber"].as_i64().unwrap()).collect();
    assert_eq!(listed, numbers[..10], "the first ten by number, 9 before 10");
    assert_eq!(by_due["overdueInvoiceCount"], 11, "the count covers the ones not listed");

    crate::preferences::set(&pool, report_center::AGING_BASIS, "transaction").await.unwrap();
    let (by_date, _) = aging(&pool, "2026-06-30").await;
    assert_eq!(by_date["agedFrom"], "invoiceDate");
    assert_eq!(bucket(&by_date, "days61Plus"), (11, 11_000), "121 days from the invoice date");
    assert_eq!(by_date["mostOverdue"][0]["daysOverdue"], 121);
    let in_app = invoices::ar_aging(&pool, "2026-06-30".parse().unwrap()).await.unwrap();
    let late = in_app.buckets.iter().find(|b| b.key == "days1To30").unwrap();
    assert_eq!((late.invoice_count, late.amount_cents), (11, Cents(11_000)), "the in-app summary still counts from the due date");
}

async fn tool(pool: &SqlitePool, name: &str, arguments: Value) -> Value {
    call(pool, 1, "tools/call", json!({ "name": name, "arguments": arguments })).await["result"].clone()
}

async fn new_account(pool: &SqlitePool, name: &str, number: Option<&str>, kind: &str, parent: Option<i64>) -> i64 {
    let input: crate::accounts::AccountInput =
        serde_json::from_value(json!({ "name": name, "accountNumber": number, "accountType": kind, "parentId": parent })).unwrap();
    crate::accounts::create_account(pool, input).await.unwrap().id
}

/// Every key a tool returns is declared in its outputSchema, and every required key is returned.
fn assert_matches_schema(tools: &Value, name: &str, data: &Value) {
    let schema = &tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == name).unwrap()["outputSchema"];
    assert_eq!(schema["type"], "object", "{name} declares what it returns");
    for key in schema["required"].as_array().unwrap() {
        assert!(data.get(key.as_str().unwrap()).is_some(), "{name}: {key} is declared required");
    }
    for key in data.as_object().unwrap().keys() {
        assert!(schema["properties"].get(key).is_some(), "{name}: {key} is returned but not declared");
    }
    for (list, rows) in data.as_object().unwrap().iter().filter(|(_, v)| v.is_array()) {
        let declared = &schema["properties"][list]["items"]["properties"];
        for key in rows.as_array().unwrap().iter().flat_map(|row| row.as_object().unwrap().keys()) {
            assert!(declared.get(key).is_some(), "{name}: {list}.{key} is returned but not declared");
        }
    }
}

/// Issues #475 and #476: one row per account with its own amount, its full name and its section,
/// and totals that add up the way they are named.
#[tokio::test]
async fn profit_and_loss_rows_have_sections_and_totals_that_add_up() {
    let pool = test_pool().await;
    let (checking, services) = (account(&pool, "1010").await, account(&pool, "4100").await);
    // A parent with nothing posted to it, a subaccount with no number, cost of goods sold and
    // a one-off sale booked to Other Income.
    let repairs = new_account(&pool, "Repairs", Some("6390"), "EXPENSE", None).await;
    let building = new_account(&pool, "Building Repairs", None, "EXPENSE", Some(repairs)).await;
    let parts = new_account(&pool, "Parts", None, "COST_OF_GOODS_SOLD", None).await;
    let asset_sale = new_account(&pool, "Sale of Asset", None, "OTHER_INCOME", None).await;
    let penalties = new_account(&pool, "Penalties", None, "OTHER_EXPENSE", None).await;
    post(&pool, "2024-02-01", checking, services, 4_300_000).await;
    post(&pool, "2024-02-10", parts, checking, 1_700_000).await;
    post(&pool, "2024-03-01", building, checking, 7_900_000).await;
    post(&pool, "2024-04-01", checking, asset_sale, 12_000_000).await;
    post(&pool, "2024-05-01", penalties, checking, 50_000).await;
    post(&pool, "2024-06-01", services, checking, 10_000).await; // a refund: income goes down

    let reply = tool(&pool, "get_profit_and_loss_summary", json!({ "startDate": "2024-01-01", "endDate": "2024-12-31" })).await;
    assert_eq!(reply["isError"], false, "{reply}");
    let pl = &reply["structuredContent"];
    let cents = |key: &str| pl[key].as_i64().unwrap();
    assert_eq!(cents("incomeCents"), 4_290_000);
    assert_eq!(cents("costOfGoodsSoldCents"), 1_700_000);
    assert_eq!(cents("grossProfitCents"), cents("incomeCents") - cents("costOfGoodsSoldCents"));
    assert_eq!(cents("operatingExpensesCents"), 7_900_000);
    assert_eq!(cents("netOperatingIncomeCents"), cents("grossProfitCents") - cents("operatingExpensesCents"));
    assert_eq!((cents("otherIncomeCents"), cents("otherExpensesCents")), (12_000_000, 50_000));
    assert_eq!(cents("netIncomeCents"), cents("netOperatingIncomeCents") + cents("otherIncomeCents") - cents("otherExpensesCents"));
    assert_eq!(cents("netIncomeCents"), 6_640_000);
    assert_eq!(cents("totalRevenueCents"), cents("incomeCents") + cents("otherIncomeCents"));
    assert_eq!(cents("totalExpensesCents"), cents("costOfGoodsSoldCents") + cents("operatingExpensesCents") + cents("otherExpensesCents"));

    let rows = pl["accounts"].as_array().unwrap();
    assert!(rows.iter().all(|r| r["amountCents"].is_i64()), "no row without an amount: {rows:?}");
    assert!(!rows.iter().any(|r| r["accountId"] == repairs), "a parent with nothing posted to it has no row");
    let row = rows.iter().find(|r| r["accountId"] == building).unwrap();
    assert_eq!(
        row,
        &json!({ "accountId": building, "accountNumber": null, "account": "Repairs:Building Repairs", "accountType": "Expense", "section": "expenses", "amountCents": 7_900_000 })
    );
    let row = rows.iter().find(|r| r["accountId"] == services).unwrap();
    assert_eq!((&row["accountNumber"], &row["section"]), (&json!("4100"), &json!("income")));
    assert!(!row["account"].as_str().unwrap().starts_with("4100"), "the number is its own field: {row}");
    for (section, total) in [
        ("income", "incomeCents"),
        ("costOfGoodsSold", "costOfGoodsSoldCents"),
        ("expenses", "operatingExpensesCents"),
        ("otherIncome", "otherIncomeCents"),
        ("otherExpenses", "otherExpensesCents"),
    ] {
        let sum: i64 = rows.iter().filter(|r| r["section"] == section).map(|r| r["amountCents"].as_i64().unwrap()).sum();
        assert_eq!(sum, cents(total), "the {section} rows add up to {total}");
    }
    let text = reply["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("income 42900.00, cost of goods sold 17000.00, gross profit 25900.00, operating expenses 79000.00"), "{text}");
    assert!(text.contains("other income 120000.00, other expenses 500.00, net income 66400.00"), "{text}");

    // The trial balance names the same account the same way, and both match what they declare.
    let tb = tool(&pool, "get_trial_balance", json!({ "asOf": "2024-12-31" })).await["structuredContent"].clone();
    let tb_row = tb["accounts"].as_array().unwrap().iter().find(|r| r["accountId"] == building).unwrap();
    assert_eq!(tb_row["account"], "Repairs:Building Repairs");
    let tools = call(&pool, 2, "tools/list", json!({})).await;
    assert_matches_schema(&tools, "get_profit_and_loss_summary", pl);
    assert_matches_schema(&tools, "get_trial_balance", &tb);
}

/// Issue #477: a date given on its own gets the other end of its own fiscal year.
#[tokio::test]
async fn profit_and_loss_fills_in_the_missing_date() {
    let pool = test_pool().await;
    let (checking, services) = (account(&pool, "1010").await, account(&pool, "4100").await);
    post(&pool, "2023-12-31", checking, services, 1_000).await;
    post(&pool, "2024-03-01", checking, services, 20_000).await;
    post(&pool, "2024-07-01", checking, services, 300_000).await;

    let only_end = tool(&pool, "get_profit_and_loss_summary", json!({ "endDate": "2024-06-30" })).await;
    assert_eq!(only_end["isError"], false, "an end date before this fiscal year is a whole answer: {only_end}");
    let pl = &only_end["structuredContent"];
    assert_eq!((&pl["startDate"], &pl["endDate"], &pl["incomeCents"]), (&json!("2024-01-01"), &json!("2024-06-30"), &json!(20_000)));

    let today = Local::now().date_naive();
    let only_start = tool(&pool, "get_profit_and_loss_summary", json!({ "startDate": "2024-01-01" })).await;
    assert_eq!(only_start["structuredContent"]["endDate"], json!(today));
    assert_eq!(only_start["structuredContent"]["incomeCents"], 320_000);

    let future = tool(&pool, "get_profit_and_loss_summary", json!({ "startDate": "2999-01-01" })).await;
    assert_eq!(future["isError"], true);
    let message = future["content"][0]["text"].as_str().unwrap();
    assert!(message.contains("startDate 2999-01-01 is after today") && message.contains("give endDate"), "{message}");
}

/// Issue #478: an argument the tool does not take is an error, never an answer for today.
#[tokio::test]
async fn unknown_arguments_are_refused() {
    let pool = test_pool().await;
    for (name, arguments, expected) in [
        ("get_trial_balance", json!({ "asof": "2024-01-01" }), "Unknown argument \"asof\". get_trial_balance takes: asOf"),
        ("get_overdue_aging_metrics", json!({ "asOf": "2024-01-01", "customer": "x" }), "Unknown argument \"customer\". get_overdue_aging_metrics takes: asOf"),
        ("get_profit_and_loss_summary", json!({ "start": "2024-01-01" }), "Unknown argument \"start\". get_profit_and_loss_summary takes: startDate, endDate"),
        ("get_trial_balance", json!("2024-01-01"), "arguments must be an object. get_trial_balance takes: asOf"),
        ("get_trial_balance", json!(["2024-01-01"]), "arguments must be an object. get_trial_balance takes: asOf"),
    ] {
        let reply = tool(&pool, name, arguments).await;
        assert_eq!(reply["isError"], true, "{reply}");
        assert_eq!(reply["content"][0]["text"], expected);
        assert!(reply.get("structuredContent").is_none());
    }
    // No arguments at all, null and an empty object all mean the defaults.
    assert_eq!(
        handle_message(&pool, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "get_trial_balance" } })).await.unwrap()["result"]
            ["isError"],
        false
    );
    assert_eq!(tool(&pool, "get_trial_balance", Value::Null).await["isError"], false);
    assert_eq!(tool(&pool, "get_trial_balance", json!({})).await["isError"], false);
    // A tool that does not exist is still a protocol error.
    assert_eq!(call(&pool, 2, "tools/call", json!({ "name": "nope", "arguments": { "x": 1 } })).await["error"]["code"], -32602);
}

/// Issue #479: numbered accounts first by number, then names ignoring case; rows carry their id.
#[tokio::test]
async fn trial_balance_lists_accounts_in_chart_order() {
    let pool = test_pool().await;
    let checking = account(&pool, "1010").await;
    let mut made = Vec::new();
    for (name, number) in [("Website", None), ("bad debt", None), ("Zebra", Some("6950")), ("Advertising", None)] {
        let id = new_account(&pool, name, number, "EXPENSE", None).await;
        post(&pool, "2026-01-05", id, checking, 1_000).await;
        made.push(id);
    }
    let tb = tool(&pool, "get_trial_balance", json!({ "asOf": "2026-12-31" })).await["structuredContent"].clone();
    let expenses: Vec<(&str, i64)> = tb["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["accountType"] == "Expense")
        .map(|r| (r["account"].as_str().unwrap(), r["accountId"].as_i64().unwrap()))
        .collect();
    assert_eq!(expenses, [("Zebra", made[2]), ("Advertising", made[3]), ("bad debt", made[1]), ("Website", made[0])]);
}
