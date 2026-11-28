//! Accounting › Clean Up Books › Subledgers vs. ledger.

use super::prelude::*;
use crate::tie_out::{self, TieOut};

handlers![get_subledger_tie_out];

/// A/R, A/P and inventory beside their reports as of a date. Reads only.
#[tauri::command]
pub async fn get_subledger_tie_out(db: State<'_, Db>, as_of: NaiveDate) -> Result<TieOut, String> {
    tie_out::tie_out(&db.pool().await, as_of).await
}
