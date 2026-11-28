// Accounting › Clean Up Books › Subledgers vs. ledger.
import { invoke } from '@tauri-apps/api/core';

export default {
  getSubledgerTieOut: (asOf) => invoke('get_subledger_tie_out', { asOf }),
};
