# Connect an AI assistant (MCP)

Tillhouse can let an AI assistant on your computer (Claude Code, Claude Desktop, Cursor or any
other MCP client) read your books: the trial balance, profit and loss, the balance sheet, one
account's transactions, and what customers owe you and what you owe vendors. The assistant can't
post, void or change anything.

## Turn it on

Access is off until an Admin turns it on.

1. Go to **Settings › AI Access (MCP)**. Under **Local AI access (Model Context Protocol)**, click
   **Turn on**. **Turn off** stops it again.
2. The status shows **● Running at http://127.0.0.1:8321/mcp**.

## Connect Claude Code

1. Under **Connect an assistant**, click **Copy command**.
2. Paste it into a terminal and press Return. It looks like this, with your token:

   `claude mcp add --transport http localbooks http://127.0.0.1:8321/mcp --header "Authorization: Bearer <token>"`

## Connect Claude Desktop, Cursor or another client

1. Click **Copy JSON**.
2. Paste it into the client's MCP configuration, as described in that client's documentation.

## What the assistant can read

Amounts come back as whole cents in your home currency.

- **Trial balance** (`get_trial_balance`): the debit or credit balance of every account with
  activity up to a date, in chart order. Nothing is closed at year end, so income and expense
  accounts show everything since your books began.
- **Profit and loss** (`get_profit_and_loss_summary`): income, cost of goods sold, gross profit,
  operating expenses, net operating income, other income, other expenses and net income for a
  date range, with each account's own amount and the section it belongs to. Accrual basis. With
  no dates it covers this fiscal year to date; with only an end date it starts at the beginning
  of that date's fiscal year.
- **Overdue receivables** (`get_overdue_aging_metrics`): what customers owed on a date, grouped as
  current, 1–30, 31–60 and 61+ days past due, with the 10 most overdue invoices. For a past date
  it shows what was open then: invoices written later are left out, and payments received later
  aren't taken off. It's the same balance as **Reports › A/R Aging**, and counts days the way
  **Preferences › Reports & Graphs** sets aging. Credit a customer hasn't used yet is shown
  beside the invoices, not subtracted inside the groups. The answer also carries the Accounts
  Receivable balance from the ledger and says when the two differ; **Accounting › Clean Up Books ›
  Subledgers vs. ledger** shows what's behind a difference.
- **Receivables by customer** (`get_receivables_by_customer`): what each customer owed on a date,
  the customer owing most first, with the same day groups, the overdue amount, how many days the
  oldest invoice is overdue and any credit not yet used. It lists 25 customers unless the
  assistant asks for more (up to 200); the totals always cover every customer.
- **Payables aging** (`get_payables_aging_metrics`): what you owed vendors on a date, grouped as
  current, 1–30, 31–60 and 61+ days past due, with the 10 most overdue bills. It's the same
  balance as **Reports › A/P Aging** and works like overdue receivables: vendor credit you haven't
  used is shown beside the bills, and the answer says when the Accounts Payable balance in the
  ledger differs. Goods received whose bills aren't entered yet are reported as a separate figure.
- **Balance sheet** (`get_balance_sheet_summary`): bank accounts (your cash position), accounts
  receivable, other assets, accounts payable, credit cards, other liabilities and equity as of a
  date, with each account's balance. Net income is this fiscal year's profit to that date, as on
  **Reports › Balance Sheet**; earlier years' profit is in Retained Earnings.
- **Transactions of one account** (`get_account_transactions`): what was posted to an account in
  a date range, oldest first, each with its debit or credit and the balance after it, as in the
  account's register. The assistant names the account by its number or name. Subaccounts aren't
  included; ask for each one. With no dates it covers this fiscal year to date. It lists 100
  transactions unless the assistant asks for more (up to 500); when the range holds more, the
  most recent ones are listed and the opening and closing balances and totals still cover the
  whole range.

If the assistant sends an argument a tool doesn't take, such as a misspelled date name, it gets
an error that names it instead of an answer for today.

## Keep it private

- The server only answers on this computer and refuses requests from web pages.
- Every request needs the access token. **Show** reveals it; **Regenerate** issues a new one, and
  assistants using the old token stop working until you update them.
- Tillhouse sends nothing anywhere itself, but the assistant may send what it reads to its AI
  provider.
- Click **Turn off** to stop it. It stays off until you turn it on again.
