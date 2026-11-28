//! Progress invoicing: an estimate invoiced in parts.

use super::prelude::*;
use crate::progress_invoicing::{self, EstimateProgress, ProgressInvoiceInput};

handlers![get_estimate_progress, create_progress_invoice];

/// What an estimate has had invoiced in parts and what is left.
#[tauri::command]
pub async fn get_estimate_progress(db: State<'_, Db>, estimate_id: i64) -> Result<EstimateProgress, String> {
    progress_invoicing::progress(&db.pool().await, estimate_id).await
}

/// Posts an invoice for part of an estimate: a percentage of it, or quantities by line.
#[tauri::command]
pub async fn create_progress_invoice(
    app: AppHandle,
    db: State<'_, Db>,
    estimate_id: i64,
    input: ProgressInvoiceInput,
    confirmed: Option<Vec<String>>,
) -> Result<InvoiceSummary, String> {
    let pool = db.pool().await;
    // The same warnings as any new invoice: its date, the stock it sells and an overdue customer.
    let planned = progress_invoicing::invoice_input(&pool, estimate_id, &input).await?;
    guards::check(&pool, guards::invoice(&planned, None), confirmed.as_deref()).await?;
    let invoice = progress_invoicing::create_progress_invoice(&pool, estimate_id, &input).await?;
    notify(&app);
    Ok(invoice)
}
