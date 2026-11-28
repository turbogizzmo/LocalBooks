// Progress invoicing: an estimate invoiced in parts.
import { invoke } from '@tauri-apps/api/core';
import { recordTransaction } from '../confirmable.js';

export default {
  getEstimateProgress: (estimateId) => invoke('get_estimate_progress', { estimateId }),
  createProgressInvoice: (estimateId, input) => recordTransaction('create_progress_invoice', { estimateId, input }),
};
