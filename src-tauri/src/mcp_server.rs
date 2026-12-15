//! Local, read-only Model Context Protocol server.
//!
//! Lets an AI assistant on this computer (Claude Code, Claude Desktop, …) read the books through
//! MCP's Streamable HTTP transport (JSON responses, no streaming): `get_trial_balance`,
//! `get_profit_and_loss_summary`, `get_balance_sheet_summary`, `get_account_transactions`,
//! `get_overdue_aging_metrics`, `get_receivables_by_customer` and `get_payables_aging_metrics`.
//!
//! Privacy and safety:
//! - Off until the user turns it on in Settings.
//! - Listens on 127.0.0.1 only and drops any connection that is not from the loopback interface.
//!   It never opens an outbound connection.
//! - Every request needs `Authorization: Bearer <token>`; the token is generated on this machine
//!   and shown only in Settings.
//! - Requests carrying an `Origin` header (web pages) or a `Host` other than this server (DNS
//!   rebinding) are refused, as the MCP specification requires.
//! - The tools only run SELECT queries; nothing here can post, void or edit.

use std::future::Future;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::export_engine::plain_amount;
use crate::ledger::db_err;
use crate::money::Cents;
use crate::{preferences, registers, report_center, statements};

pub const DEFAULT_PORT: u16 = 8321;
pub const ENDPOINT_PATH: &str = "/mcp";
/// Newest first; the first entry is offered when a client asks for a version we do not know.
pub const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const CONFIG_FILE: &str = "mcp.json";
const MAX_HEAD_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Open connections served at once; each is also bounded by REQUEST_TIMEOUT and the size limits.
const MAX_CONNECTIONS: usize = 16;

// ------------------------------------------------------------------------------------------------
// Settings (stored next to config.json, outside any company file)
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub token: Option<String>,
}

pub fn read_config(config_dir: &Path) -> McpConfig {
    let path = config_dir.join(CONFIG_FILE);
    restrict_to_owner(&path);
    std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// The file holds the access token, so it is readable by its owner only (as `instance.json`).
pub fn write_config(config_dir: &Path, config: &McpConfig) -> Result<(), String> {
    std::fs::create_dir_all(config_dir).map_err(|e| format!("MCP_CONFIG: cannot create {}: {e}", config_dir.display()))?;
    let json = serde_json::to_vec_pretty(config).map_err(|e| format!("MCP_CONFIG: {e}"))?;
    let path = config_dir.join(CONFIG_FILE);
    crate::instance::write_private(&path, &json).map_err(|e| format!("MCP_CONFIG: cannot write {}: {e}", path.display()))
}

/// Older versions wrote `mcp.json` with the default umask (often 0644): tighten it to 0600.
fn restrict_to_owner(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.permissions().mode() & 0o077 != 0 {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// A 256-bit random token as 64 hex characters, from the operating system's random source.
pub fn new_token() -> String {
    match crate::crypto::random::<32>() {
        Ok(bytes) => bytes.iter().map(|b| format!("{b:02x}")).collect(),
        Err(_) => fallback_token(),
    }
}

/// Only if the system's random source fails: SipHash outputs under keys that the standard library
/// seeds from the operating system, so the token still cannot be predicted without those keys.
fn fallback_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    (0..4u64)
        .map(|i| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(i);
            h.write_u128(nanos);
            h.write_u32(std::process::id());
            format!("{:016x}", h.finish())
        })
        .collect()
}

pub(crate) fn tokens_match(given: &str, expected: &str) -> bool {
    // Constant time in the token length, so response timing does not reveal a matching prefix.
    given.len() == expected.len() && given.bytes().zip(expected.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

// ------------------------------------------------------------------------------------------------
// Tools
// ------------------------------------------------------------------------------------------------

fn tool_definitions() -> Value {
    let date = |description: &str| json!({ "type": "string", "format": "date", "description": description });
    let read_only = json!({ "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false });
    json!([
        {
            "name": "get_trial_balance",
            "title": "Trial balance",
            "description": "Debit and credit balance of every account with activity, from posted journal entries up to and including asOf (default today), in chart order: by account type, then numbered accounts by number, then the rest by name. Nothing is closed to equity at year end, so income and expense accounts carry everything posted since the books began; use get_profit_and_loss_summary for one period. Amounts are integer cents in the home currency. Debits always equal credits.",
            "inputSchema": { "type": "object", "properties": { "asOf": date("Balance date, YYYY-MM-DD") }, "additionalProperties": false },
            "outputSchema": trial_balance_output_schema(),
            "annotations": read_only
        },
        {
            "name": "get_profit_and_loss_summary",
            "title": "Profit and loss summary",
            "description": "Profit and loss for a date range, accrual basis: income, cost of goods sold, gross profit (income less cost of goods sold), operating expenses, net operating income, other income, other expenses and net income, with each account's own amount and the section it belongs to. Default range: the current fiscal year to date; with only endDate, from the start of the fiscal year that date falls in. An amount is positive in its section's usual direction, so a negative income row reduces income. totalRevenueCents is income plus other income; totalExpensesCents is cost of goods sold plus operating and other expenses. Amounts are integer cents in the home currency.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "startDate": date("First day, YYYY-MM-DD. Default: the first day of the fiscal year endDate falls in"),
                    "endDate": date("Last day, YYYY-MM-DD. Default: today")
                },
                "additionalProperties": false
            },
            "outputSchema": profit_and_loss_output_schema(),
            "annotations": read_only
        },
        {
            "name": "get_overdue_aging_metrics",
            "title": "Overdue receivables aging",
            "description": "What customers owed as of asOf (default today): open invoices grouped by days past due (current, 1-30, 31-60, 61+), the overdue share, and the 10 most overdue invoices. Balances are as of that date: later invoices are left out and later payments are not taken off. Buckets hold invoices only; credit not yet used is unusedCreditCents, and netReceivableCents is invoices less that credit. ledgerReceivableCents is the Accounts Receivable balance in the ledger on the same date and agreesWithLedger says whether the two match. Days are counted from the due date, or from the invoice date when the company's aging preference says so (agedFrom). Amounts are integer cents in the home currency.",
            "inputSchema": { "type": "object", "properties": { "asOf": date("Aging date, YYYY-MM-DD") }, "additionalProperties": false },
            "outputSchema": aging_output_schema(&RECEIVABLE),
            "annotations": read_only
        },
        {
            "name": "get_payables_aging_metrics",
            "title": "Payables aging",
            "description": "What the company owed vendors as of asOf (default today): open bills grouped by days past due (current, 1-30, 31-60, 61+), the overdue share, and the 10 most overdue bills. Balances are as of that date: later bills are left out and later payments are not taken off. Buckets hold bills only; vendor credit not yet used is unusedCreditCents, and netPayableCents is bills less that credit. ledgerPayableCents is the Accounts Payable balance in the ledger on the same date and agreesWithLedger says whether the two match. receivedNotBilledCents is goods received whose bills are not entered yet; it is not part of any other figure. Days are counted from the due date, or from the bill date when the company's aging preference says so (agedFrom). Amounts are integer cents in the home currency.",
            "inputSchema": { "type": "object", "properties": { "asOf": date("Aging date, YYYY-MM-DD") }, "additionalProperties": false },
            "outputSchema": aging_output_schema(&PAYABLE),
            "annotations": read_only
        },
        {
            "name": "get_balance_sheet_summary",
            "title": "Balance sheet summary",
            "description": "Balance sheet as of asOf (default today): bank accounts (the cash position), accounts receivable, other current assets, fixed and other assets, total assets; accounts payable, credit cards, other current and long-term liabilities, total liabilities; and equity, with each account's own balance and the section it belongs to. An amount is positive in its section's usual direction, so accumulated depreciation is a negative fixed asset. netIncomeCents is the profit of the fiscal year asOf falls in (from fiscalYearStart); it is part of totalEquityCents but is not an account row, and earlier years' profit is in the Retained Earnings account. totalAssetsCents equals totalLiabilitiesAndEquityCents when balanced is true. Amounts are integer cents in the home currency.",
            "inputSchema": { "type": "object", "properties": { "asOf": date("Balance date, YYYY-MM-DD") }, "additionalProperties": false },
            "outputSchema": balance_sheet_output_schema(),
            "annotations": read_only
        },
        {
            "name": "get_account_transactions",
            "title": "Transactions of one account",
            "description": "The posted transactions of one account for a date range, oldest first, each with its debit or credit and the account's balance after it. Name the account with accountId (as the other tools return it) or account (its number or name), not both. Only lines posted to the account itself are listed, not those of its subaccounts. Default range: the current fiscal year to date; with only endDate, from the start of the fiscal year that date falls in. At most limit rows are returned (default 100, most 500); when the range holds more, truncated is true and the rows are the most recent ones, while transactionCount, totalDebitCents, totalCreditCents and the opening and closing balances still cover the whole range. Balances are positive on the account's normal side (normalBalance). Amounts are integer cents in the home currency.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "accountId": { "type": "integer", "description": "The account's id, as accountId in the other tools' rows" },
                    "account": { "type": "string", "description": "The account's number, or its name (full name with parents separated by colons when the short name is not unique)" },
                    "startDate": date("First day, YYYY-MM-DD. Default: the first day of the fiscal year endDate falls in"),
                    "endDate": date("Last day, YYYY-MM-DD. Default: today"),
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_TRANSACTION_ROWS, "description": "Most rows to return. Default 100" }
                },
                "additionalProperties": false
            },
            "outputSchema": account_transactions_output_schema(),
            "annotations": read_only
        },
        {
            "name": "get_receivables_by_customer",
            "title": "Receivables by customer",
            "description": "What each customer owed as of asOf (default today), the customer owing most first: open invoices in total and by days past due (current, 1-30, 31-60, 61+), the overdue amount, the days the oldest invoice is overdue, credit not yet used, and netCents (invoices less that credit). At most limit customers are returned (default 25, most 200); customerCount and the totals cover every customer. Same balances and day counting as get_overdue_aging_metrics. Amounts are integer cents in the home currency.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "asOf": date("Aging date, YYYY-MM-DD"),
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_CUSTOMER_ROWS, "description": "Most customers to return. Default 25" }
                },
                "additionalProperties": false
            },
            "outputSchema": receivables_by_customer_output_schema(),
            "annotations": read_only
        }
    ])
}

fn trial_balance_output_schema() -> Value {
    let cents = json!({ "type": "integer" });
    json!({
        "type": "object",
        "properties": {
            "asOf": { "type": "string", "format": "date" },
            "accounts": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "accountId": { "type": "integer" },
                        "accountNumber": { "type": ["string", "null"] },
                        "account": { "type": "string", "description": "Full name, parents first, separated by colons" },
                        "accountType": { "type": "string" },
                        "debitCents": cents,
                        "creditCents": cents
                    },
                    "required": ["accountId", "accountNumber", "account", "accountType", "debitCents", "creditCents"]
                }
            },
            "totalDebitCents": cents,
            "totalCreditCents": cents,
            "balanced": { "type": "boolean" }
        },
        "required": ["asOf", "accounts", "totalDebitCents", "totalCreditCents", "balanced"]
    })
}

fn profit_and_loss_output_schema() -> Value {
    let cents = json!({ "type": "integer" });
    json!({
        "type": "object",
        "properties": {
            "startDate": { "type": "string", "format": "date" },
            "endDate": { "type": "string", "format": "date" },
            "incomeCents": cents,
            "costOfGoodsSoldCents": cents,
            "grossProfitCents": cents,
            "operatingExpensesCents": cents,
            "netOperatingIncomeCents": cents,
            "otherIncomeCents": cents,
            "otherExpensesCents": cents,
            "netIncomeCents": cents,
            "totalRevenueCents": cents,
            "totalExpensesCents": cents,
            "accounts": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "accountId": { "type": "integer" },
                        "accountNumber": { "type": ["string", "null"] },
                        "account": { "type": "string", "description": "Full name, parents first, separated by colons" },
                        "accountType": { "type": "string" },
                        "section": { "type": "string", "enum": ["income", "costOfGoodsSold", "expenses", "otherIncome", "otherExpenses"] },
                        "amountCents": cents
                    },
                    "required": ["accountId", "accountNumber", "account", "accountType", "section", "amountCents"]
                }
            }
        },
        "required": [
            "startDate", "endDate", "incomeCents", "costOfGoodsSoldCents", "grossProfitCents", "operatingExpensesCents", "netOperatingIncomeCents",
            "otherIncomeCents", "otherExpensesCents", "netIncomeCents", "totalRevenueCents", "totalExpensesCents", "accounts"
        ]
    })
}

fn aging_output_schema(side: &AgingSide) -> Value {
    let cents = json!({ "type": "integer" });
    let mut properties = json!({
        "asOf": { "type": "string", "format": "date" },
        "agedFrom": { "type": "string", "enum": ["dueDate", side.date_key] },
        "totalOpenCents": cents,
        side.open_count_key: { "type": "integer" },
        "overdueCents": cents,
        side.overdue_count_key: { "type": "integer" },
        "overdueShareBasisPoints": { "type": "integer", "description": format!("Overdue share of open {}s in 1/100 of a percent", side.document) },
        "unusedCreditCents": cents,
        side.net_key: cents,
        side.ledger_key: cents,
        "agreesWithLedger": { "type": "boolean" },
        "buckets": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": { "bucket": { "type": "string" }, "label": { "type": "string" }, side.count_key: { "type": "integer" }, "amountCents": cents },
                "required": ["bucket", "label", side.count_key, "amountCents"]
            }
        },
        "mostOverdue": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    side.number_key: { "type": if side.payable { json!(["string", "null"]) } else { json!(["integer", "string", "null"]) } },
                    side.party_key: { "type": "string" },
                    side.date_key: { "type": "string", "format": "date" },
                    "dueDate": { "type": "string", "format": "date" },
                    "daysOverdue": { "type": "integer" },
                    "openCents": cents
                },
                "required": [side.number_key, side.party_key, "dueDate", "daysOverdue", "openCents"]
            }
        }
    });
    let mut required = vec![
        "asOf",
        "totalOpenCents",
        "overdueCents",
        side.overdue_count_key,
        "overdueShareBasisPoints",
        "unusedCreditCents",
        side.net_key,
        side.ledger_key,
        "agreesWithLedger",
        "buckets",
        "mostOverdue",
    ];
    if side.payable {
        properties["receivedNotBilledCents"] = cents;
        required.push("receivedNotBilledCents");
    }
    json!({ "type": "object", "properties": properties, "required": required })
}

fn balance_sheet_output_schema() -> Value {
    let cents = json!({ "type": "integer" });
    let mut properties = json!({
        "asOf": { "type": "string", "format": "date" },
        "fiscalYearStart": { "type": "string", "format": "date" },
        "totalCurrentAssetsCents": cents,
        "totalAssetsCents": cents,
        "totalCurrentLiabilitiesCents": cents,
        "totalLiabilitiesCents": cents,
        "equityAccountsCents": cents,
        "netIncomeCents": cents,
        "totalEquityCents": cents,
        "totalLiabilitiesAndEquityCents": cents,
        "balanced": { "type": "boolean" },
        "differenceCents": cents,
        "accounts": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "accountId": { "type": "integer" },
                    "accountNumber": { "type": ["string", "null"] },
                    "account": { "type": "string", "description": "Full name, parents first, separated by colons" },
                    "accountType": { "type": "string" },
                    "section": { "type": "string", "enum": BS_SECTIONS.iter().map(|(_, key, _)| *key).collect::<Vec<_>>() },
                    "amountCents": cents
                },
                "required": ["accountId", "accountNumber", "account", "accountType", "section", "amountCents"]
            }
        }
    });
    let mut required: Vec<String> = properties.as_object().map(|p| p.keys().cloned().collect()).unwrap_or_default();
    for (_, key, _) in BS_SECTIONS.iter().filter(|(code, _, _)| *code != "EQUITY") {
        properties[format!("{key}Cents")] = cents.clone();
        required.push(format!("{key}Cents"));
    }
    json!({ "type": "object", "properties": properties, "required": required })
}

fn account_transactions_output_schema() -> Value {
    let cents = json!({ "type": "integer" });
    let text = json!({ "type": ["string", "null"] });
    json!({
        "type": "object",
        "properties": {
            "accountId": { "type": "integer" },
            "accountNumber": text,
            "account": { "type": "string", "description": "Full name, parents first, separated by colons" },
            "accountType": { "type": "string" },
            "normalBalance": { "type": "string", "enum": ["debit", "credit"] },
            "startDate": { "type": "string", "format": "date" },
            "endDate": { "type": "string", "format": "date" },
            "openingBalanceCents": cents,
            "closingBalanceCents": cents,
            "totalDebitCents": cents,
            "totalCreditCents": cents,
            "transactionCount": { "type": "integer", "description": "Lines posted to the account in the range, including any not returned" },
            "truncated": { "type": "boolean" },
            "transactions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "date": { "type": "string", "format": "date" },
                        "entryNumber": { "type": "integer", "description": "The journal entry's number" },
                        "type": { "type": "string", "description": "What posted it, for example INVOICE, CHECK, BILL or JOURNAL" },
                        "number": { "type": ["string", "null"], "description": "The document's own number: check, invoice, bill or reference number" },
                        "name": { "type": ["string", "null"], "description": "Customer or vendor" },
                        "memo": text,
                        "otherAccount": { "type": ["string", "null"], "description": "The other account of the transaction, or -Split- when there are several" },
                        "debitCents": cents,
                        "creditCents": cents,
                        "balanceCents": { "type": "integer", "description": "The account's balance after this line" },
                        "voided": { "type": "boolean", "description": "True for a voided transaction; its reversing entry is listed too" }
                    },
                    "required": ["date", "entryNumber", "type", "number", "name", "memo", "otherAccount", "debitCents", "creditCents", "balanceCents", "voided"]
                }
            }
        },
        "required": [
            "accountId", "accountNumber", "account", "accountType", "normalBalance", "startDate", "endDate", "openingBalanceCents", "closingBalanceCents",
            "totalDebitCents", "totalCreditCents", "transactionCount", "truncated", "transactions"
        ]
    })
}

fn receivables_by_customer_output_schema() -> Value {
    let cents = json!({ "type": "integer" });
    json!({
        "type": "object",
        "properties": {
            "asOf": { "type": "string", "format": "date" },
            "agedFrom": { "type": "string", "enum": ["dueDate", "invoiceDate"] },
            "customerCount": { "type": "integer", "description": "Customers with an open invoice or unused credit, including any not returned" },
            "totalOpenCents": cents,
            "overdueCents": cents,
            "unusedCreditCents": cents,
            "netReceivableCents": cents,
            "truncated": { "type": "boolean" },
            "customers": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "customer": { "type": "string" },
                        "openInvoiceCount": { "type": "integer" },
                        "openCents": cents,
                        "currentCents": cents,
                        "days1To30Cents": cents,
                        "days31To60Cents": cents,
                        "days61PlusCents": cents,
                        "overdueCents": cents,
                        "oldestDaysOverdue": { "type": "integer", "description": "Days the oldest open invoice is overdue; 0 when none is" },
                        "unusedCreditCents": cents,
                        "netCents": cents
                    },
                    "required": [
                        "customer", "openInvoiceCount", "openCents", "currentCents", "days1To30Cents", "days31To60Cents", "days61PlusCents", "overdueCents",
                        "oldestDaysOverdue", "unusedCreditCents", "netCents"
                    ]
                }
            }
        },
        "required": ["asOf", "agedFrom", "customerCount", "totalOpenCents", "overdueCents", "unusedCreditCents", "netReceivableCents", "truncated", "customers"]
    })
}

/// The arguments each tool takes. Anything else is refused, so a misspelled name ("asof") is an
/// error the assistant can read instead of an answer for the default date.
fn tool_arguments(tool: &str) -> Option<&'static [&'static str]> {
    Some(match tool {
        "get_trial_balance" | "get_overdue_aging_metrics" | "get_payables_aging_metrics" | "get_balance_sheet_summary" => &["asOf"],
        "get_profit_and_loss_summary" => &["startDate", "endDate"],
        "get_account_transactions" => &["accountId", "account", "startDate", "endDate", "limit"],
        "get_receivables_by_customer" => &["asOf", "limit"],
        _ => return None,
    })
}

fn check_args(tool: &str, args: &Value, allowed: &[&str]) -> Result<(), String> {
    let takes = format!("{tool} takes: {}", allowed.join(", "));
    let Some(given) = args.as_object() else {
        return Err(format!("arguments must be an object. {takes}"));
    };
    match given.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(unknown) => Err(format!("Unknown argument \"{unknown}\". {takes}")),
        None => Ok(()),
    }
}

fn date_arg(args: &Value, key: &str) -> Result<Option<NaiveDate>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => s.parse().map(Some).map_err(|_| format!("{key} must be a date in YYYY-MM-DD form")),
        Some(_) => Err(format!("{key} must be a date in YYYY-MM-DD form")),
    }
}

/// A whole number given as a JSON integer; 12.0, "12" and 12.5 are refused.
fn int_arg(args: &Value, key: &str) -> Result<Option<i64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_i64().map(Some).ok_or_else(|| format!("{key} must be a whole number")),
    }
}

/// The most rows to return: `default` when not given, otherwise 1 to `max`.
fn limit_arg(args: &Value, default: usize, max: usize) -> Result<usize, String> {
    match int_arg(args, "limit")? {
        None => Ok(default),
        Some(n) => usize::try_from(n).ok().filter(|n| (1..=max).contains(n)).ok_or_else(|| format!("limit must be from 1 to {max}")),
    }
}

/// `startDate` and `endDate`, with the fiscal year to date for whichever is missing.
async fn date_range(pool: &SqlitePool, args: &Value) -> Result<(NaiveDate, NaiveDate), String> {
    let today = Local::now().date_naive();
    let fiscal_month = preferences::fiscal_start_month(pool).await?;
    let (start, end) = match (date_arg(args, "startDate")?, date_arg(args, "endDate")?) {
        (Some(start), Some(end)) => (start, end),
        // The year the end date falls in, not this year: an earlier end date is a whole answer.
        (None, Some(end)) => (preferences::fiscal_year_bounds(end, fiscal_month).0, end),
        (Some(start), None) if start > today => return Err(format!("startDate {start} is after today ({today}); give endDate as well")),
        (Some(start), None) => (start, today),
        (None, None) => (preferences::fiscal_year_bounds(today, fiscal_month).0, today),
    };
    if start > end {
        return Err("startDate must be on or before endDate".into());
    }
    Ok((start, end))
}

async fn trial_balance(pool: &SqlitePool, args: &Value) -> Result<(Value, String), String> {
    let as_of = date_arg(args, "asOf")?.unwrap_or_else(|| Local::now().date_naive());
    let rows: Vec<(i64, Option<String>, String, String, i64, i64)> = sqlx::query_as(
        "SELECT c.id, c.account_number, c.full_name, c.account_type_name,
                SUM(p.debit_cents) AS debits, SUM(p.credit_cents) AS credits
         FROM v_posted_lines p JOIN v_chart_of_accounts c ON c.id = p.account_id
         WHERE p.entry_date <= ?1
         GROUP BY c.id HAVING SUM(p.debit_cents) <> SUM(p.credit_cents)
         ORDER BY c.type_sort_order, c.account_number IS NULL, c.account_number, c.full_name COLLATE NOCASE",
    )
    .bind(as_of.to_string())
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    let (mut total_debit, mut total_credit) = (0i64, 0i64);
    let mut lines = Vec::new();
    let mut text = format!("Trial balance as of {as_of}\n");
    for (id, number, name, kind, debits, credits) in rows {
        let net = debits - credits;
        let (debit, credit) = if net > 0 { (net, 0) } else { (0, -net) };
        total_debit += debit;
        total_credit += credit;
        let label = number.as_deref().map(|n| format!("{n} {name}")).unwrap_or_else(|| name.clone());
        text.push_str(&format!("{label} ({kind}): debit {} credit {}\n", plain_amount(debit), plain_amount(credit)));
        lines.push(json!({ "accountId": id, "accountNumber": number, "account": name, "accountType": kind, "debitCents": debit, "creditCents": credit }));
    }
    text.push_str(&format!("Totals: debit {} credit {}", plain_amount(total_debit), plain_amount(total_credit)));
    let data = json!({
        "asOf": as_of,
        "accounts": lines,
        "totalDebitCents": total_debit,
        "totalCreditCents": total_credit,
        "balanced": total_debit == total_credit
    });
    Ok((data, text))
}

/// The sections of the statement, in order, with the account type each one holds.
const PL_SECTIONS: [(&str, &str); 5] = [
    ("INCOME", "income"),
    ("COST_OF_GOODS_SOLD", "costOfGoodsSold"),
    ("EXPENSE", "expenses"),
    ("OTHER_INCOME", "otherIncome"),
    ("OTHER_EXPENSE", "otherExpenses"),
];

async fn profit_and_loss(pool: &SqlitePool, args: &Value) -> Result<(Value, String), String> {
    let (start, end) = date_range(pool, args).await?;
    let pl = statements::profit_and_loss(pool, start, end).await?;

    let chart: Vec<(i64, Option<String>, String, String, String)> =
        sqlx::query_as("SELECT id, account_number, full_name, account_type, account_type_name FROM v_chart_of_accounts")
            .fetch_all(pool)
            .await
            .map_err(db_err)?;
    let chart: std::collections::HashMap<i64, (Option<String>, String, String, String)> =
        chart.into_iter().map(|(id, number, name, kind, kind_name)| (id, (number, name, kind, kind_name))).collect();

    // One row per account with postings of its own. The statement's own lines also carry headings
    // and "Total <parent>" rows, and a parent with nothing posted to it has no amount.
    let overflow = || "RPT_OVERFLOW: amount out of range".to_string();
    let mut sections = [Cents::ZERO; 5];
    let mut accounts = Vec::new();
    for line in pl.lines.iter().filter(|l| matches!(l.kind, statements::LineKind::Account)) {
        let (Some(amount), Some(id)) = (line.amount_cents, line.account_id) else { continue };
        let Some((number, name, kind, kind_name)) = chart.get(&id) else { continue };
        let Some(idx) = PL_SECTIONS.iter().position(|(code, _)| code == kind) else { continue };
        sections[idx] = sections[idx].checked_add(amount).ok_or_else(overflow)?;
        accounts.push(json!({ "accountId": id, "accountNumber": number, "account": name, "accountType": kind_name, "section": PL_SECTIONS[idx].1, "amountCents": amount }));
    }
    let [income, cogs, expenses, other_income, other_expenses] = sections;
    let net_operating = pl.gross_profit_cents.checked_sub(expenses).ok_or_else(overflow)?;
    let net = net_operating.checked_add(other_income).and_then(|n| n.checked_sub(other_expenses)).ok_or_else(overflow)?;
    if income.checked_sub(cogs) != Some(pl.gross_profit_cents) || net != pl.net_income_cents {
        return Err("RPT_MISMATCH: the account rows do not add up to the statement's totals".into());
    }

    let text = format!(
        "Profit and loss {start} to {end}: income {}, cost of goods sold {}, gross profit {}, operating expenses {}, net operating income {}, other income {}, other expenses {}, net income {}",
        plain_amount(income.get()),
        plain_amount(cogs.get()),
        plain_amount(pl.gross_profit_cents.get()),
        plain_amount(expenses.get()),
        plain_amount(net_operating.get()),
        plain_amount(other_income.get()),
        plain_amount(other_expenses.get()),
        plain_amount(pl.net_income_cents.get())
    );
    let data = json!({
        "startDate": start,
        "endDate": end,
        "incomeCents": income,
        "costOfGoodsSoldCents": cogs,
        "grossProfitCents": pl.gross_profit_cents,
        "operatingExpensesCents": expenses,
        "netOperatingIncomeCents": net_operating,
        "otherIncomeCents": other_income,
        "otherExpensesCents": other_expenses,
        "netIncomeCents": pl.net_income_cents,
        "totalRevenueCents": pl.total_revenue_cents,
        "totalExpensesCents": pl.total_expenses_cents,
        "accounts": accounts
    });
    Ok((data, text))
}

/// How many invoices or bills `mostOverdue` lists.
const MOST_OVERDUE_LIMIT: usize = 10;
/// Rows `get_account_transactions` returns when no limit is given, and the most it returns.
const DEFAULT_TRANSACTION_ROWS: usize = 100;
const MAX_TRANSACTION_ROWS: usize = 500;
/// Customers `get_receivables_by_customer` returns when no limit is given, and the most it returns.
const DEFAULT_CUSTOMER_ROWS: usize = 25;
const MAX_CUSTOMER_ROWS: usize = 200;

fn count_of(n: i64, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// The words and keys that differ between the receivables and the payables aging tools.
struct AgingSide {
    payable: bool,
    /// "invoice" or "bill".
    document: &'static str,
    heading: &'static str,
    credit_label: &'static str,
    net_label: &'static str,
    account_label: &'static str,
    account_type: &'static str,
    party_key: &'static str,
    number_key: &'static str,
    date_key: &'static str,
    count_key: &'static str,
    open_count_key: &'static str,
    overdue_count_key: &'static str,
    net_key: &'static str,
    ledger_key: &'static str,
}

const RECEIVABLE: AgingSide = AgingSide {
    payable: false,
    document: "invoice",
    heading: "Receivables",
    credit_label: "Unused customer credit",
    net_label: "net receivable",
    account_label: "Accounts Receivable",
    account_type: "ACCOUNTS_RECEIVABLE",
    party_key: "customer",
    number_key: "invoiceNumber",
    date_key: "invoiceDate",
    count_key: "invoiceCount",
    open_count_key: "openInvoiceCount",
    overdue_count_key: "overdueInvoiceCount",
    net_key: "netReceivableCents",
    ledger_key: "ledgerReceivableCents",
};

const PAYABLE: AgingSide = AgingSide {
    payable: true,
    document: "bill",
    heading: "Payables",
    credit_label: "Unused vendor credit",
    net_label: "net payable",
    account_label: "Accounts Payable",
    account_type: "ACCOUNTS_PAYABLE",
    party_key: "vendor",
    number_key: "billNumber",
    date_key: "billDate",
    count_key: "billCount",
    open_count_key: "openBillCount",
    overdue_count_key: "overdueBillCount",
    net_key: "netPayableCents",
    ledger_key: "ledgerPayableCents",
};

/// The four groups the aging tools report, by days past due.
const AGING_BUCKETS: [(&str, &str); 4] = [("current", "Current"), ("days1To30", "1–30 days"), ("days31To60", "31–60 days"), ("days61Plus", "61+ days")];

fn aging_bucket(days_past_due: i64) -> usize {
    match days_past_due {
        d if d <= 0 => 0,
        1..=30 => 1,
        31..=60 => 2,
        _ => 3,
    }
}

/// The balance of the side's control accounts in the ledger as of a date (home currency), positive
/// on the side they normally carry: debit for Accounts Receivable, credit for Accounts Payable.
async fn ledger_control_balance(pool: &SqlitePool, side: &AgingSide, as_of: NaiveDate) -> Result<Cents, String> {
    let sum = if side.payable { "p.credit_cents - p.debit_cents" } else { "p.debit_cents - p.credit_cents" };
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COALESCE(SUM({sum}), 0)
         FROM v_posted_lines p JOIN chart_of_accounts a ON a.id = p.account_id
         WHERE a.account_type = ?1 AND p.entry_date <= ?2"
    )))
    .bind(side.account_type)
    .bind(as_of)
    .fetch_one(pool)
    .await
    .map_err(db_err)
}

/// `get_overdue_aging_metrics` (invoices) and `get_payables_aging_metrics` (bills).
async fn aging_metrics(pool: &SqlitePool, args: &Value, side: &AgingSide) -> Result<(Value, String), String> {
    let as_of = date_arg(args, "asOf")?.unwrap_or_else(|| Local::now().date_naive());
    let overflow = || format!("AGING_OVERFLOW: open {}s are too large to add up", side.document);
    // Balances as of the date, the same figures as Reports › A/R Aging and A/P Aging.
    let report = report_center::aging(pool, side.payable, as_of).await?;

    // Invoices (or bills) only in the buckets, so they add up to the documents listed; credit not
    // yet used (credit memos, payments not applied, vendor credits) is reported beside them.
    let mut buckets = [(0i64, Cents::ZERO); 4];
    let mut unused_credit = Cents::ZERO;
    for item in &report.items {
        if !item.open_cents.is_positive() {
            unused_credit = unused_credit.checked_sub(item.open_cents).ok_or_else(overflow)?;
            continue;
        }
        let bucket = &mut buckets[aging_bucket(item.days_past_due)];
        bucket.0 += 1;
        bucket.1 = bucket.1.checked_add(item.open_cents).ok_or_else(overflow)?;
    }
    let total_open = Cents::checked_sum(buckets.iter().map(|b| b.1)).ok_or_else(overflow)?;
    let open_count: i64 = buckets.iter().map(|b| b.0).sum();
    let overdue_cents = Cents::checked_sum(buckets[1..].iter().map(|b| b.1)).ok_or_else(overflow)?;
    let overdue_count: i64 = buckets[1..].iter().map(|b| b.0).sum();
    // Integer basis points (1/100 of a percent), rounded half up, so no floating point is involved.
    let share_bp = if total_open.is_positive() { crate::ledger::mul_div_round(overdue_cents.get(), 10_000, total_open.get()).unwrap_or(0) } else { 0 };

    let mut late: Vec<&report_center::AgingItem> = report.items.iter().filter(|i| i.open_cents.is_positive() && i.days_past_due > 0).collect();
    // Most days late first; ties by document number as a number ("9" before "10"), then as text,
    // then by name (two vendors can use the same bill number).
    let by_number = |i: &report_center::AgingItem| (i.number.as_deref().and_then(|n| n.parse::<i64>().ok()).unwrap_or(i64::MAX), i.number.clone());
    late.sort_by(|a, b| b.days_past_due.cmp(&a.days_past_due).then_with(|| by_number(a).cmp(&by_number(b))).then_with(|| a.party_name.cmp(&b.party_name)));
    let most_overdue: Vec<Value> = late
        .iter()
        .take(MOST_OVERDUE_LIMIT)
        .map(|i| {
            // Invoice numbers are whole numbers; anything else, and every bill number (the vendor's
            // own reference, where 0042 is not 42), is passed through as text.
            let as_integer = i.number.as_deref().filter(|_| !side.payable).and_then(|n| n.parse::<i64>().ok());
            let number = as_integer.map(Value::from).unwrap_or_else(|| json!(i.number));
            json!({ side.number_key: number, side.party_key: i.party_name, side.date_key: i.date, "dueDate": i.due_date, "daysOverdue": i.days_past_due, "openCents": i.open_cents })
        })
        .collect();

    let ledger = ledger_control_balance(pool, side, as_of).await?;
    let agrees = ledger == report.total_cents;
    let mut text = format!(
        "{} as of {as_of}: {} open on {}, {} overdue on {} ({}.{:02}% of open {}s).",
        side.heading,
        plain_amount(total_open.get()),
        count_of(open_count, side.document),
        plain_amount(overdue_cents.get()),
        count_of(overdue_count, side.document),
        share_bp / 100,
        share_bp % 100,
        side.document
    );
    if !unused_credit.is_zero() {
        text.push_str(&format!(" {} {}; {} {}.", side.credit_label, plain_amount(unused_credit.get()), side.net_label, plain_amount(report.total_cents.get())));
    }
    if !report.received_not_billed_cents.is_zero() {
        text.push_str(&format!(" Goods received and not yet billed: {} (not included above).", plain_amount(report.received_not_billed_cents.get())));
    }
    if !agrees {
        text.push_str(&format!(
            " The ledger's {} balance is {}, which differs from the {} {}: see Accounting › Clean Up Books › Subledgers vs. ledger.",
            side.account_label,
            plain_amount(ledger.get()),
            side.net_label,
            plain_amount(report.total_cents.get())
        ));
    }
    let buckets: Vec<Value> = AGING_BUCKETS
        .iter()
        .zip(buckets)
        .map(|((key, label), (count, amount))| json!({ "bucket": key, "label": label, side.count_key: count, "amountCents": amount }))
        .collect();
    let mut data = json!({
        "asOf": as_of,
        "agedFrom": if report.basis == "TRANSACTION" { side.date_key } else { "dueDate" },
        "totalOpenCents": total_open,
        side.open_count_key: open_count,
        "overdueCents": overdue_cents,
        side.overdue_count_key: overdue_count,
        "overdueShareBasisPoints": share_bp,
        "unusedCreditCents": unused_credit,
        side.net_key: report.total_cents,
        side.ledger_key: ledger,
        "agreesWithLedger": agrees,
        "buckets": buckets,
        "mostOverdue": most_overdue
    });
    if side.payable {
        data["receivedNotBilledCents"] = json!(report.received_not_billed_cents);
    }
    Ok((data, text))
}

/// One customer's open invoices and unused credit.
#[derive(Default)]
struct CustomerBalance {
    name: String,
    invoice_count: i64,
    buckets: [Cents; 4],
    oldest_days_overdue: i64,
    unused_credit: Cents,
    net: Cents,
}

async fn receivables_by_customer(pool: &SqlitePool, args: &Value) -> Result<(Value, String), String> {
    let as_of = date_arg(args, "asOf")?.unwrap_or_else(|| Local::now().date_naive());
    let limit = limit_arg(args, DEFAULT_CUSTOMER_ROWS, MAX_CUSTOMER_ROWS)?;
    let overflow = || "AGING_OVERFLOW: open invoices are too large to add up".to_string();
    let report = report_center::aging(pool, false, as_of).await?;

    // The report's items come grouped by customer, one group per row of Reports › A/R Aging.
    // Invoices go in the groups by days past due and credit not yet used beside them, as in
    // get_overdue_aging_metrics.
    let mut customers: Vec<CustomerBalance> = Vec::new();
    for item in &report.items {
        if customers.last().map(|c| c.name.as_str()) != Some(item.party_name.as_str()) {
            customers.push(CustomerBalance { name: item.party_name.clone(), ..Default::default() });
        }
        let Some(customer) = customers.last_mut() else { continue };
        customer.net = customer.net.checked_add(item.open_cents).ok_or_else(overflow)?;
        if !item.open_cents.is_positive() {
            customer.unused_credit = customer.unused_credit.checked_sub(item.open_cents).ok_or_else(overflow)?;
            continue;
        }
        let bucket = &mut customer.buckets[aging_bucket(item.days_past_due)];
        *bucket = bucket.checked_add(item.open_cents).ok_or_else(overflow)?;
        customer.invoice_count += 1;
        customer.oldest_days_overdue = customer.oldest_days_overdue.max(item.days_past_due);
    }

    let (mut total_open, mut total_overdue, mut total_credit) = (Cents::ZERO, Cents::ZERO, Cents::ZERO);
    let mut rows = Vec::with_capacity(customers.len());
    for customer in &customers {
        let open = Cents::checked_sum(customer.buckets).ok_or_else(overflow)?;
        let overdue = Cents::checked_sum(customer.buckets[1..].iter().copied()).ok_or_else(overflow)?;
        total_open = total_open.checked_add(open).ok_or_else(overflow)?;
        total_overdue = total_overdue.checked_add(overdue).ok_or_else(overflow)?;
        total_credit = total_credit.checked_add(customer.unused_credit).ok_or_else(overflow)?;
        rows.push((customer, open, overdue));
    }
    // Owing most first; the same net amount in name order.
    rows.sort_by(|(a, ..), (b, ..)| b.net.cmp(&a.net).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));

    let mut text = format!(
        "Receivables by customer as of {as_of}: {} owed on open invoices by {} ({} overdue); net of unused credit {}.",
        plain_amount(total_open.get()),
        count_of(rows.len() as i64, "customer"),
        plain_amount(total_overdue.get()),
        plain_amount(report.total_cents.get())
    );
    let truncated = rows.len() > limit;
    if truncated {
        text.push_str(&format!(" The {limit} owing most are listed."));
    }
    let listed: Vec<Value> = rows
        .iter()
        .take(limit)
        .map(|(customer, open, overdue)| {
            text.push_str(&format!("\n{}: {} net, {} overdue", customer.name, plain_amount(customer.net.get()), plain_amount(overdue.get())));
            json!({
                "customer": customer.name,
                "openInvoiceCount": customer.invoice_count,
                "openCents": open,
                "currentCents": customer.buckets[0],
                "days1To30Cents": customer.buckets[1],
                "days31To60Cents": customer.buckets[2],
                "days61PlusCents": customer.buckets[3],
                "overdueCents": overdue,
                "oldestDaysOverdue": customer.oldest_days_overdue.max(0),
                "unusedCreditCents": customer.unused_credit,
                "netCents": customer.net
            })
        })
        .collect();
    let data = json!({
        "asOf": as_of,
        "agedFrom": if report.basis == "TRANSACTION" { "invoiceDate" } else { "dueDate" },
        "customerCount": rows.len(),
        "totalOpenCents": total_open,
        "overdueCents": total_overdue,
        "unusedCreditCents": total_credit,
        "netReceivableCents": report.total_cents,
        "truncated": truncated,
        "customers": listed
    });
    Ok((data, text))
}

/// The balance sheet's sections in statement order: the account type each one holds, its key in
/// the answer, and its heading.
const BS_SECTIONS: [(&str, &str, &str); 10] = [
    ("BANK", "bankAccounts", "bank accounts"),
    ("ACCOUNTS_RECEIVABLE", "accountsReceivable", "accounts receivable"),
    ("OTHER_CURRENT_ASSET", "otherCurrentAssets", "other current assets"),
    ("FIXED_ASSET", "fixedAssets", "fixed assets"),
    ("OTHER_ASSET", "otherAssets", "other assets"),
    ("ACCOUNTS_PAYABLE", "accountsPayable", "accounts payable"),
    ("CREDIT_CARD", "creditCards", "credit cards"),
    ("OTHER_CURRENT_LIABILITY", "otherCurrentLiabilities", "other current liabilities"),
    ("LONG_TERM_LIABILITY", "longTermLiabilities", "long-term liabilities"),
    ("EQUITY", "equity", "equity"),
];

async fn balance_sheet(pool: &SqlitePool, args: &Value) -> Result<(Value, String), String> {
    let as_of = date_arg(args, "asOf")?.unwrap_or_else(|| Local::now().date_naive());
    let bs = statements::balance_sheet(pool, as_of).await?;

    let chart: Vec<(i64, Option<String>, String, String, String)> =
        sqlx::query_as("SELECT id, account_number, full_name, account_type, account_type_name FROM v_chart_of_accounts")
            .fetch_all(pool)
            .await
            .map_err(db_err)?;
    let chart: std::collections::HashMap<i64, (Option<String>, String, String, String)> =
        chart.into_iter().map(|(id, number, name, kind, kind_name)| (id, (number, name, kind, kind_name))).collect();

    // One row per account with a balance of its own, as in get_profit_and_loss_summary. The
    // statement's Net Income line is not an account and is reported as netIncomeCents.
    let overflow = || "RPT_OVERFLOW: amount out of range".to_string();
    let mut sections = [Cents::ZERO; 10];
    let mut accounts = Vec::new();
    for line in bs.lines.iter().filter(|l| matches!(l.kind, statements::LineKind::Account)) {
        let (Some(amount), Some(id)) = (line.amount_cents, line.account_id) else { continue };
        let Some((number, name, kind, kind_name)) = chart.get(&id) else { continue };
        let Some(idx) = BS_SECTIONS.iter().position(|(code, ..)| code == kind) else { continue };
        sections[idx] = sections[idx].checked_add(amount).ok_or_else(overflow)?;
        accounts.push(json!({ "accountId": id, "accountNumber": number, "account": name, "accountType": kind_name, "section": BS_SECTIONS[idx].1, "amountCents": amount }));
    }
    let sum = |range: std::ops::Range<usize>| Cents::checked_sum(sections[range].iter().copied()).ok_or_else(overflow);
    let (current_assets, assets) = (sum(0..3)?, sum(0..5)?);
    let (current_liabilities, liabilities) = (sum(5..8)?, sum(5..9)?);
    let equity = sections[9].checked_add(bs.net_income_cents).ok_or_else(overflow)?;
    if assets != bs.total_assets_cents || liabilities != bs.total_liabilities_cents || equity != bs.total_equity_cents {
        return Err("RPT_MISMATCH: the account rows do not add up to the statement's totals".into());
    }
    let liabilities_and_equity = liabilities.checked_add(equity).ok_or_else(overflow)?;

    let mut text = format!(
        "Balance sheet as of {as_of}: total assets {} (bank accounts {}, accounts receivable {}), total liabilities {} (accounts payable {}, credit cards {}), total equity {} including net income {} since {}.",
        plain_amount(assets.get()),
        plain_amount(sections[0].get()),
        plain_amount(sections[1].get()),
        plain_amount(liabilities.get()),
        plain_amount(sections[5].get()),
        plain_amount(sections[6].get()),
        plain_amount(equity.get()),
        plain_amount(bs.net_income_cents.get()),
        bs.fiscal_year_start
    );
    if !bs.is_balanced {
        text.push_str(&format!(" Assets differ from liabilities and equity by {}.", plain_amount(bs.difference_cents.get())));
    }
    let mut data = json!({
        "asOf": as_of,
        "fiscalYearStart": bs.fiscal_year_start,
        "totalCurrentAssetsCents": current_assets,
        "totalAssetsCents": assets,
        "totalCurrentLiabilitiesCents": current_liabilities,
        "totalLiabilitiesCents": liabilities,
        "equityAccountsCents": sections[9],
        "netIncomeCents": bs.net_income_cents,
        "totalEquityCents": equity,
        "totalLiabilitiesAndEquityCents": liabilities_and_equity,
        "balanced": bs.is_balanced,
        "differenceCents": bs.difference_cents,
        "accounts": accounts
    });
    for ((_, key, _), amount) in BS_SECTIONS.iter().zip(sections).filter(|((code, ..), _)| *code != "EQUITY") {
        data[format!("{key}Cents")] = json!(amount);
    }
    Ok((data, text))
}

/// The account `accountId` or `account` (a number or a name) names: its id and account number.
async fn account_arg(pool: &SqlitePool, args: &Value) -> Result<(i64, Option<String>), String> {
    let name = match args.get("account") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim()),
        Some(_) => return Err("account must be an account number or name".into()),
    };
    match (int_arg(args, "accountId")?, name) {
        (Some(_), Some(_)) => Err("Give accountId or account, not both".into()),
        (None, None) => Err("Give accountId or account; get_trial_balance lists accounts with their ids".into()),
        (Some(id), None) => {
            let number: Option<Option<String>> =
                sqlx::query_scalar("SELECT account_number FROM chart_of_accounts WHERE id = ?1").bind(id).fetch_optional(pool).await.map_err(db_err)?;
            number.map(|number| (id, number)).ok_or_else(|| format!("No account has accountId {id}; get_trial_balance lists accounts with their ids"))
        }
        (None, Some(name)) => {
            let found: Vec<(i64, Option<String>, String)> = sqlx::query_as(
                "SELECT id, account_number, full_name FROM v_chart_of_accounts
                 WHERE account_number = ?1 OR full_name = ?1 COLLATE NOCASE OR name = ?1 COLLATE NOCASE
                 ORDER BY full_name COLLATE NOCASE",
            )
            .bind(name)
            .fetch_all(pool)
            .await
            .map_err(db_err)?;
            // A number wins over a name, and a full name over a subaccount's short name.
            let by_number: Vec<_> = found.iter().filter(|(_, number, _)| number.as_deref() == Some(name)).collect();
            let by_full_name: Vec<_> = found.iter().filter(|(_, _, full)| full.to_lowercase() == name.to_lowercase()).collect();
            let chosen = match (by_number.as_slice(), by_full_name.as_slice(), found.as_slice()) {
                ([one], ..) | (_, [one], _) => Some(*one),
                (_, _, [one]) => Some(one),
                _ => None,
            };
            match chosen {
                Some((id, number, _)) => Ok((*id, number.clone())),
                None if found.is_empty() => Err(format!("No account has the number or name \"{name}\"; get_trial_balance lists accounts")),
                None => Err(format!(
                    "More than one account matches \"{name}\": {}. Give the full name or accountId",
                    found.iter().map(|(id, _, full)| format!("{full} (accountId {id})")).collect::<Vec<_>>().join(", ")
                )),
            }
        }
    }
}

async fn account_transactions(pool: &SqlitePool, args: &Value) -> Result<(Value, String), String> {
    let limit = limit_arg(args, DEFAULT_TRANSACTION_ROWS, MAX_TRANSACTION_ROWS)?;
    let (account_id, account_number) = account_arg(pool, args).await?;
    let (start, end) = date_range(pool, args).await?;
    // The same rows and running balance as the account's register in the app.
    let register = registers::account_register(pool, account_id, Some(start), Some(end), false).await?;

    let overflow = || "RPT_OVERFLOW: amount out of range".to_string();
    let (mut total_debit, mut total_credit) = (0i64, 0i64);
    for row in &register.rows {
        total_debit = total_debit.checked_add(row.debit_cents).ok_or_else(overflow)?;
        total_credit = total_credit.checked_add(row.credit_cents).ok_or_else(overflow)?;
    }
    let count = register.rows.len();
    let truncated = count > limit;
    let label = account_number.as_deref().map(|n| format!("{n} {}", register.account_name)).unwrap_or_else(|| register.account_name.clone());
    let mut text = format!(
        "{label} ({}) {start} to {end}: opening balance {}, debits {}, credits {}, closing balance {}, {}.",
        register.account_type_name,
        plain_amount(register.opening_balance_cents),
        plain_amount(total_debit),
        plain_amount(total_credit),
        plain_amount(register.ending_balance_cents),
        count_of(count as i64, "transaction")
    );
    if truncated {
        text.push_str(&format!(" The most recent {limit} are listed."));
    }
    let transactions: Vec<Value> = register.rows[count.saturating_sub(limit)..]
        .iter()
        .map(|row| {
            let detail =
                [row.num.as_deref(), row.party_name.as_deref(), row.memo.as_deref()].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>();
            text.push_str(&format!(
                "\n{} {}{}{}: debit {} credit {} balance {}",
                row.entry_date,
                row.source_type,
                if detail.is_empty() { "" } else { " " },
                detail.join(" · "),
                plain_amount(row.debit_cents),
                plain_amount(row.credit_cents),
                plain_amount(row.balance_cents)
            ));
            json!({
                "date": row.entry_date,
                "entryNumber": row.entry_number,
                "type": row.source_type,
                "number": row.num,
                "name": row.party_name,
                "memo": row.memo,
                "otherAccount": row.split,
                "debitCents": row.debit_cents,
                "creditCents": row.credit_cents,
                "balanceCents": row.balance_cents,
                "voided": row.is_voided
            })
        })
        .collect();
    let data = json!({
        "accountId": account_id,
        "accountNumber": account_number,
        "account": register.account_name,
        "accountType": register.account_type_name,
        "normalBalance": if register.is_debit_normal { "debit" } else { "credit" },
        "startDate": start,
        "endDate": end,
        "openingBalanceCents": register.opening_balance_cents,
        "closingBalanceCents": register.ending_balance_cents,
        "totalDebitCents": total_debit,
        "totalCreditCents": total_credit,
        "transactionCount": count,
        "truncated": truncated,
        "transactions": transactions
    });
    Ok((data, text))
}

async fn call_tool(pool: &SqlitePool, name: &str, args: &Value) -> Option<Result<(Value, String), String>> {
    if let Err(err) = check_args(name, args, tool_arguments(name)?) {
        return Some(Err(err));
    }
    Some(match name {
        "get_trial_balance" => trial_balance(pool, args).await,
        "get_profit_and_loss_summary" => profit_and_loss(pool, args).await,
        "get_overdue_aging_metrics" => aging_metrics(pool, args, &RECEIVABLE).await,
        "get_payables_aging_metrics" => aging_metrics(pool, args, &PAYABLE).await,
        "get_balance_sheet_summary" => balance_sheet(pool, args).await,
        "get_account_transactions" => account_transactions(pool, args).await,
        "get_receivables_by_customer" => receivables_by_customer(pool, args).await,
        _ => return None,
    })
}

// ------------------------------------------------------------------------------------------------
// JSON-RPC 2.0 / MCP message handling
// ------------------------------------------------------------------------------------------------

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// Handles one JSON-RPC message. Returns `None` for notifications and client responses, which get
/// an HTTP 202 with no body.
pub async fn handle_message(pool: &SqlitePool, message: Value) -> Option<Value> {
    if message.is_array() {
        return Some(rpc_error(Value::Null, -32600, "Batch requests are not supported"));
    }
    let id = message.get("id").cloned();
    if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(rpc_error(id.unwrap_or(Value::Null), -32600, "Invalid Request: jsonrpc must be \"2.0\""));
    }
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        // A response to a server request (we never send any) or garbage without an id.
        return id
            .filter(|_| message.get("result").is_none() && message.get("error").is_none())
            .map(|id| rpc_error(id, -32600, "Invalid Request: method is required"));
    };
    let id = id?; // notifications (no id) are acknowledged without a body
    let params = message.get("params").cloned().unwrap_or(Value::Null);

    Some(match method {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(Value::as_str).unwrap_or_default();
            let version = PROTOCOL_VERSIONS.iter().find(|v| **v == requested).copied().unwrap_or(PROTOCOL_VERSIONS[0]);
            rpc_result(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "localbooks", "title": "Tillhouse", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "Read-only accounting summaries and account transactions from the Tillhouse company file open on this computer. All amounts are integer cents in the company's home currency; divide by 100 for display. Nothing here can change the books."
                }),
            )
        }
        "ping" => rpc_result(id, json!({})),
        "tools/list" => rpc_result(id, json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
            // Leaving `arguments` out, or sending null, means no arguments.
            let args = params.get("arguments").filter(|a| !a.is_null()).cloned().unwrap_or_else(|| json!({}));
            match call_tool(pool, name, &args).await {
                None => rpc_error(id, -32602, &format!("Unknown tool: {name}")),
                Some(Ok((data, text))) => rpc_result(id, json!({ "content": [{ "type": "text", "text": text }], "structuredContent": data, "isError": false })),
                Some(Err(err)) => rpc_result(id, json!({ "content": [{ "type": "text", "text": err }], "isError": true })),
            }
        }
        other => rpc_error(id, -32601, &format!("Method not found: {other}")),
    })
}

// ------------------------------------------------------------------------------------------------
// HTTP transport
// ------------------------------------------------------------------------------------------------

#[derive(Debug)]
struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

struct Response {
    status: u16,
    body: Option<Value>,
    extra_headers: &'static [(&'static str, &'static str)],
}

impl Response {
    fn json(status: u16, body: Value) -> Self {
        Self { status, body: Some(body), extra_headers: &[] }
    }

    fn refuse(status: u16, message: &str) -> Self {
        Self::json(status, json!({ "error": message }))
    }

    fn to_bytes(&self) -> Vec<u8> {
        let reason = match self.status {
            200 => "OK",
            202 => "Accepted",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            408 => "Request Timeout",
            413 => "Payload Too Large",
            415 => "Unsupported Media Type",
            _ => "Error",
        };
        let body = self.body.as_ref().map(|b| b.to_string()).unwrap_or_default();
        let mut head = format!("HTTP/1.1 {} {reason}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n", self.status, body.len());
        if self.body.is_some() {
            head.push_str("Content-Type: application/json\r\n");
        }
        for (k, v) in self.extra_headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(body.as_bytes());
        bytes
    }
}

async fn read_request(stream: &mut TcpStream) -> Result<Request, Response> {
    let mut buf = Vec::with_capacity(4096);
    let head_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > MAX_HEAD_BYTES {
            return Err(Response::refuse(413, "Request headers too large"));
        }
        let mut chunk = [0u8; 4096];
        let n = stream.read(&mut chunk).await.map_err(|_| Response::refuse(400, "Unreadable request"))?;
        if n == 0 {
            return Err(Response::refuse(400, "Incomplete request"));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = std::str::from_utf8(&buf[..head_end]).map_err(|_| Response::refuse(400, "Request headers must be UTF-8"))?;
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().unwrap_or_default().split(' ');
    let (method, path) = match (request_line.next(), request_line.next()) {
        (Some(m), Some(p)) if !m.is_empty() => (m.to_string(), p.to_string()),
        _ => return Err(Response::refuse(400, "Malformed request line")),
    };
    let headers: Vec<(String, String)> =
        lines.filter_map(|line| line.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    if headers.iter().any(|(k, _)| k == "transfer-encoding") {
        return Err(Response::refuse(400, "Chunked request bodies are not supported; send Content-Length"));
    }
    let length = match headers.iter().find(|(k, _)| k == "content-length") {
        None => 0,
        Some((_, v)) => v.parse::<usize>().map_err(|_| Response::refuse(400, "Invalid Content-Length"))?,
    };
    if length > MAX_BODY_BYTES {
        return Err(Response::refuse(413, "Request body too large"));
    }
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < length {
        let mut chunk = vec![0u8; (length - body.len()).min(64 * 1024)];
        let n = stream.read(&mut chunk).await.map_err(|_| Response::refuse(400, "Unreadable request body"))?;
        if n == 0 {
            return Err(Response::refuse(400, "Incomplete request body"));
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(length);
    Ok(Request { method, path, headers, body })
}

/// Transport-level checks, in the order a client is most likely to need to fix them.
fn check_request(req: &Request, token: &str, port: u16) -> Result<(), Response> {
    if req.header("origin").is_some() {
        return Err(Response::refuse(403, "Requests from web pages are not accepted"));
    }
    let host_ok = req.header("host").is_some_and(|h| h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"));
    if !host_ok {
        return Err(Response::refuse(403, "Invalid Host header"));
    }
    if req.path.split('?').next() != Some(ENDPOINT_PATH) {
        return Err(Response::refuse(404, "The MCP endpoint is /mcp"));
    }
    if req.method != "POST" {
        return Err(Response { status: 405, body: Some(json!({ "error": "Use POST" })), extra_headers: &[("Allow", "POST")] });
    }
    // The scheme name is matched ignoring case (RFC 9110 §11.1); the token is compared exactly.
    let bearer = req.header("authorization").and_then(|v| v.split_once(' ')).filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer")).map(|(_, t)| t.trim());
    if !bearer.is_some_and(|given| tokens_match(given, token)) {
        return Err(Response {
            status: 401,
            body: Some(json!({ "error": "Missing or wrong access token" })),
            extra_headers: &[("WWW-Authenticate", "Bearer realm=\"Tillhouse\"")],
        });
    }
    if !req.header("content-type").is_some_and(|v| v.to_ascii_lowercase().starts_with("application/json")) {
        return Err(Response::refuse(415, "Content-Type must be application/json"));
    }
    if let Some(version) = req.header("mcp-protocol-version") {
        if !PROTOCOL_VERSIONS.contains(&version) {
            return Err(Response::refuse(400, "Unsupported MCP-Protocol-Version"));
        }
    }
    Ok(())
}

/// Yields the live company file's pool for each request, so a restore or File › Open is followed.
pub type PoolSource = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = SqlitePool> + Send>> + Send + Sync>;

async fn serve_connection(mut stream: TcpStream, token: &str, port: u16, pools: &PoolSource) {
    let response = match tokio::time::timeout(REQUEST_TIMEOUT, read_request(&mut stream)).await {
        Err(_) => Response::refuse(408, "Request timed out"),
        Ok(Err(response)) => response,
        Ok(Ok(req)) => match check_request(&req, token, port) {
            Err(response) => response,
            Ok(()) => match serde_json::from_slice::<Value>(&req.body) {
                Err(_) => Response::json(400, rpc_error(Value::Null, -32700, "Parse error")),
                Ok(message) => match handle_message(&pools().await, message).await {
                    Some(reply) => Response::json(200, reply),
                    None => Response { status: 202, body: None, extra_headers: &[] },
                },
            },
        },
    };
    let _ = stream.write_all(&response.to_bytes()).await;
    let _ = stream.shutdown().await;
}

/// A running server. Dropping it (or calling [`ServerHandle::stop`]) closes the listening socket.
pub struct ServerHandle {
    pub addr: SocketAddr,
    shutdown: tokio::sync::watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl ServerHandle {
    pub async fn stop(self) {
        let _ = self.shutdown.send(true);
        let _ = self.task.await;
    }
}

/// Starts listening on 127.0.0.1:`port` (0 picks a free port).
pub async fn start(port: u16, token: String, pools: PoolSource) -> Result<ServerHandle, String> {
    if token.len() < 32 {
        return Err("MCP_TOKEN: the access token is missing".into());
    }
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port))).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            format!("MCP_PORT_IN_USE: another program is already using port {port} on this computer")
        } else {
            format!("MCP_BIND: cannot listen on 127.0.0.1:{port}: {e}")
        }
    })?;
    let addr = listener.local_addr().map_err(|e| format!("MCP_BIND: {e}"))?;
    let (shutdown, mut stopped) = tokio::sync::watch::channel(false);
    let token: Arc<str> = token.into();
    let connections = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = stopped.changed() => break,
                accepted = listener.accept() => {
                    let Ok((stream, peer)) = accepted else { continue };
                    if !peer.ip().is_loopback() {
                        continue; // unreachable while bound to 127.0.0.1; kept as a second guard
                    }
                    // At most MAX_CONNECTIONS at once; further connections are closed straight away.
                    let Ok(permit) = connections.clone().try_acquire_owned() else { continue };
                    let (token, pools) = (token.clone(), pools.clone());
                    tokio::spawn(async move {
                        serve_connection(stream, &token, addr.port(), &pools).await;
                        drop(permit);
                    });
                }
            }
        }
    });
    Ok(ServerHandle { addr, shutdown, task })
}

// ------------------------------------------------------------------------------------------------
// App integration: on/off state shown in Settings
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatus {
    pub enabled: bool,
    pub running: bool,
    pub url: String,
    pub token: Option<String>,
    pub error: Option<String>,
}

/// Owns the running server (if any) and its settings file.
pub struct McpService {
    config_dir: std::path::PathBuf,
    pools: PoolSource,
    inner: tokio::sync::Mutex<(Option<ServerHandle>, Option<String>)>,
}

impl McpService {
    pub fn new(config_dir: std::path::PathBuf, pools: PoolSource) -> Self {
        Self { config_dir, pools, inner: tokio::sync::Mutex::new((None, None)) }
    }

    pub async fn status(&self) -> McpStatus {
        let config = read_config(&self.config_dir);
        let inner = self.inner.lock().await;
        let addr = inner.0.as_ref().map(|h| h.addr).unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], DEFAULT_PORT)));
        McpStatus {
            enabled: config.enabled,
            running: inner.0.is_some(),
            url: format!("http://{addr}{ENDPOINT_PATH}"),
            token: config.token,
            error: inner.1.clone(),
        }
    }

    /// Starts the server if the saved settings say it should run (called at launch).
    pub async fn start_if_enabled(&self) {
        let config = read_config(&self.config_dir);
        if config.enabled {
            if let Some(token) = config.token {
                self.restart(token).await;
            }
        }
    }

    async fn restart(&self, token: String) {
        let mut inner = self.inner.lock().await;
        if let Some(handle) = inner.0.take() {
            handle.stop().await;
        }
        match start(DEFAULT_PORT, token, self.pools.clone()).await {
            Ok(handle) => *inner = (Some(handle), None),
            Err(err) => *inner = (None, Some(err)),
        }
    }

    pub async fn set_enabled(&self, enabled: bool) -> Result<McpStatus, String> {
        let mut config = read_config(&self.config_dir);
        config.enabled = enabled;
        if enabled && config.token.is_none() {
            config.token = Some(new_token());
        }
        write_config(&self.config_dir, &config)?;
        if enabled {
            self.restart(config.token.clone().expect("set above")).await;
        } else {
            let mut inner = self.inner.lock().await;
            if let Some(handle) = inner.0.take() {
                handle.stop().await;
            }
            inner.1 = None;
        }
        Ok(self.status().await)
    }

    /// Issues a new token; the old one stops working immediately.
    pub async fn regenerate_token(&self) -> Result<McpStatus, String> {
        let mut config = read_config(&self.config_dir);
        let token = new_token();
        config.token = Some(token.clone());
        write_config(&self.config_dir, &config)?;
        if config.enabled {
            self.restart(token).await;
        }
        Ok(self.status().await)
    }

    pub async fn shutdown(&self) {
        if let Some(handle) = self.inner.lock().await.0.take() {
            handle.stop().await;
        }
    }
}

#[cfg(test)]
mod tests;
