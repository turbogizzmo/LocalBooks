//! Reads the archive QuickBooks Online's **Export data** tool makes: one `.zip` holding a workbook
//! per report and list the user left switched on. Intuit's help page "Export reports, lists, and
//! more from QuickBooks Online" names them: General ledger, Profit and loss, Balance sheet, Trial
//! balance and Journal under Reports, and Customers, Employees and Vendors (Suppliers) under
//! Lists.
//!
//! The archive is opened here and its workbooks are handed to the report reader
//! ([`crate::report_import`]), so they go through the same staging sandbox, account mapping and
//! journal or full import as report exports chosen one by one:
//!
//! - the **Journal** gives every transaction. When the archive also has the General ledger, the
//!   Journal is used and the General ledger is left out (each holds every transaction).
//! - **Customers** and **Vendors** fill the contact lists.
//! - the **Balance sheet** gives what a Journal can't: each balance sheet account's type (from the
//!   section it is listed under) and its balance, which the import is then checked against. It is
//!   turned into the rows of an account listing for the report reader. Retained Earnings and Net
//!   Income are worked out by the report rather than posted, so they are not checked.
//! - Profit and loss, Trial balance and Employees are not needed and are named as skipped.
//!
//! The archive carries no record of which invoice a payment paid (no report in it has one), so a
//! full import applies payments to the oldest open invoices and bills, as it does for any report
//! export.
//!
//! A zip is untrusted input: the number of files and their unpacked sizes are capped.

use std::collections::HashSet;
use std::io::{Cursor, Read};

use crate::bank::parse_amount_cents;
use crate::report_import;

/// Most files an archive may hold. The tool writes eight.
const MAX_FILES: usize = 64;
/// Largest single workbook, unpacked.
const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
/// Largest archive, unpacked.
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const HEADER_SEARCH_ROWS: usize = 40;

/// What an archive held.
#[derive(Debug, Default)]
pub struct Unpacked {
    /// Files for [`report_import::read_files`]: the archive's own reports and lists, and the
    /// account listing made from its Balance sheet.
    pub files: Vec<(String, Vec<u8>)>,
    /// Files left out and why, and what the Balance sheet was used for, for the wizard to say.
    pub notes: Vec<String>,
    /// The name of the account listing made from the Balance sheet, when there is one.
    pub balance_sheet: Option<String>,
}

fn key(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The account type a Balance sheet section gives its accounts, as the report reader's account
/// listing names types; `Some(None)` for a section that only groups other sections.
fn section(label: &str) -> Option<Option<&'static str>> {
    Some(match key(label).as_str() {
        "assets" | "currentassets" | "liabilitiesandequity" | "liabilities" | "currentliabilities" | "liabilitiesandshareholdersequity" => None,
        "bankaccounts" => Some("Bank"),
        "accountsreceivable" => Some("Accounts receivable"),
        "othercurrentassets" => Some("Other Current Asset"),
        "fixedassets" => Some("Fixed Asset"),
        "otherassets" => Some("Other Asset"),
        "accountspayable" => Some("Accounts payable"),
        "creditcards" => Some("Credit Card"),
        "othercurrentliabilities" => Some("Other Current Liability"),
        "longtermliabilities" => Some("Long Term Liability"),
        "equity" | "shareholdersequity" => Some("Equity"),
        _ => return None,
    })
}

/// A Balance sheet line the report works out instead of reading from an account.
fn computed(label: &str) -> bool {
    matches!(key(label).as_str(), "netincome" | "netprofit" | "profitfortheyear" | "retainedearnings")
}

struct Group {
    label: String,
    /// The account type, when this group is a typed section.
    kind: Option<&'static str>,
    /// A parent account: its name is part of its sub-accounts' paths.
    is_account: bool,
}

/// One account of a Balance sheet: full name (`Parent:Child`), type name, and balance as shown.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SheetAccount {
    pub path: String,
    pub kind: &'static str,
    pub balance_cents: Option<i64>,
}

/// The accounts of a QuickBooks Online Balance sheet, or `None` when the sheet is not one. The
/// report is a label column and a `Total` column under title rows; sections and parent accounts
/// open with their name and close with a `Total <name>` row.
pub(crate) fn balance_sheet_accounts(grid: &[Vec<String>]) -> Option<Vec<SheetAccount>> {
    let head = grid.iter().take(HEADER_SEARCH_ROWS).position(|row| {
        let filled: Vec<&String> = row.iter().filter(|c| !c.trim().is_empty()).collect();
        filled.len() == 1 && key(filled[0]) == "total"
    })?;
    if !grid[..head].iter().flatten().any(|c| key(c).contains("balancesheet")) {
        return None;
    }
    let total_col = grid[head].iter().position(|c| key(c) == "total")?;
    let rows: Vec<(&str, Option<&str>)> = grid[head + 1..]
        .iter()
        .filter_map(|row| {
            let label = row.iter().take(total_col).map(|c| c.trim()).find(|c| !c.is_empty())?;
            Some((label, row.get(total_col).map(|c| c.trim()).filter(|c| !c.is_empty())))
        })
        .collect();
    let closes: HashSet<String> = rows.iter().filter_map(|(label, _)| label.to_lowercase().strip_prefix("total ").map(key)).collect();

    let mut stack: Vec<Group> = Vec::new();
    let mut accounts = Vec::new();
    for (label, amount) in rows {
        // A `Total <name>` row closes the open group of that name. With no such group open, it is
        // an account that happens to be called "Total …" and is read like any other.
        if let Some(name) = label.to_lowercase().strip_prefix("total ").map(key) {
            if let Some(at) = stack.iter().rposition(|g| key(&g.label) == name) {
                stack.truncate(at);
                continue;
            }
            if amount.is_none() || section(&label["total ".len()..]).is_some() {
                continue;
            }
        }
        let kind = stack.iter().rev().find_map(|g| g.kind);
        let innermost_same = stack.last().is_some_and(|g| key(&g.label) == key(label));
        let opens = closes.contains(&key(label)) && !(amount.is_some() && innermost_same);
        if opens {
            if let (Some(section_kind), false) = (section(label), kind.is_some() && amount.is_some()) {
                stack.push(Group { label: label.to_string(), kind: section_kind, is_account: false });
                continue;
            }
        }
        // An account: a line with an amount, or a parent account that only heads its sub-accounts.
        let Some(kind) = kind else { continue };
        if amount.is_none() && !opens {
            continue;
        }
        let mut path: Vec<&str> = stack.iter().filter(|g| g.is_account).map(|g| g.label.as_str()).collect();
        path.push(label);
        let path = path.join(":");
        if key(label) != "netincome" && key(label) != "netprofit" && key(label) != "profitfortheyear" {
            let balance_cents = if computed(label) { None } else { amount.and_then(|a| parse_amount_cents(a).ok()) };
            accounts.push(SheetAccount { path, kind, balance_cents });
        }
        if opens {
            stack.push(Group { label: label.to_string(), kind: None, is_account: true });
        }
    }
    Some(accounts)
}

/// The Balance sheet's accounts as an account listing the report reader recognises.
fn listing(accounts: &[SheetAccount]) -> Result<Vec<u8>, String> {
    let mut out = csv::Writer::from_writer(Vec::new());
    let failed = |e: csv::Error| format!("ARCHIVE_UNREADABLE: the Balance sheet could not be turned into an account listing ({e})");
    out.write_record(["Account", "Type", "Balance"]).map_err(failed)?;
    for a in accounts {
        let balance = a.balance_cents.map(crate::ledger::format_cents).unwrap_or_default();
        out.write_record([a.path.as_str(), a.kind, balance.as_str()]).map_err(failed)?;
    }
    out.into_inner().map_err(|e| format!("ARCHIVE_UNREADABLE: {e}"))
}

/// Opens an Export data archive and sorts its files into what the report reader takes and what
/// is left out. Fails when the file is not a zip, holds more than the caps allow, or has neither
/// a Journal nor a General ledger and no list either.
pub fn unpack(archive_name: &str, bytes: &[u8]) -> Result<Unpacked, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("ARCHIVE_UNREADABLE: {archive_name} is not a zip archive ({e})"))?;
    if zip.len() > MAX_FILES {
        return Err(format!("ARCHIVE_TOO_MANY_FILES: {archive_name} holds {} files; an Export data archive holds a handful of workbooks", zip.len()));
    }
    let mut out = Unpacked::default();
    let mut total = 0u64;
    // (name, bytes, what the report reader calls it)
    let mut recognised: Vec<(String, Vec<u8>, &'static str)> = Vec::new();
    for n in 0..zip.len() {
        let mut entry = zip.by_index(n).map_err(|e| format!("ARCHIVE_UNREADABLE: {archive_name}: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        // The file's own name, without folders: nothing is written to disk, and a name is only shown.
        let name = String::from_utf8_lossy(entry.name_raw()).rsplit(['/', '\\']).next().unwrap_or_default().to_string();
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        if name.starts_with('.') || name.starts_with("~$") {
            continue;
        }
        if !report_import::EXTENSIONS.contains(&ext.as_str()) {
            out.notes.push(format!("{name}: not a workbook, skipped"));
            continue;
        }
        let mut data = Vec::new();
        entry.by_ref().take(MAX_FILE_BYTES + 1).read_to_end(&mut data).map_err(|e| format!("ARCHIVE_UNREADABLE: {archive_name}: {name}: {e}"))?;
        total += data.len() as u64;
        if data.len() as u64 > MAX_FILE_BYTES || total > MAX_TOTAL_BYTES {
            return Err(format!("ARCHIVE_TOO_LARGE: {archive_name}: {name} unpacks to more than Tillhouse reads from an archive"));
        }
        match report_import::kind_of(&name, &data) {
            Ok(kind) => recognised.push((name, data, kind)),
            Err(why) => {
                let sheet = report_import::grids(&name, &data).ok().and_then(|grids| grids.iter().find_map(|g| balance_sheet_accounts(g)));
                match sheet {
                    Some(accounts) if accounts.is_empty() => {
                        out.notes.push(format!("{name}: Balance sheet, but none of its section headings were recognised, so it was not used"));
                    }
                    Some(accounts) if out.balance_sheet.is_none() => {
                        let checked = accounts.iter().filter(|a| a.balance_cents.is_some()).count();
                        let listing_name = format!("{name} (account types and balances).csv");
                        out.notes.push(format!(
                            "{name}: Balance sheet, used for {} account types and {checked} balances to check the import against",
                            accounts.len()
                        ));
                        out.files.push((listing_name.clone(), listing(&accounts)?));
                        out.balance_sheet = Some(listing_name);
                    }
                    Some(_) => out.notes.push(format!("{name}: a second Balance sheet, skipped")),
                    None if why.starts_with("REPORT_NEEDS_DEBIT_CREDIT") => return Err(why),
                    None => out.notes.push(format!("{name}: not needed, skipped (the Journal holds every transaction)")),
                }
            }
        }
    }
    let has_journal = recognised.iter().any(|(_, _, kind)| *kind == "Journal");
    for (name, data, kind) in recognised {
        if has_journal && kind == "General Ledger" {
            out.notes.push(format!("{name}: General ledger, skipped because the Journal holds the same transactions"));
        } else {
            out.files.push((name, data));
        }
    }
    if out.files.is_empty() {
        return Err(format!(
            "ARCHIVE_NOTHING_TO_READ: {archive_name} has no Journal, General ledger, Balance sheet or contact list. In QuickBooks Online choose Settings, then Export data, \
             leave Journal switched on and set the date range to All dates"
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
