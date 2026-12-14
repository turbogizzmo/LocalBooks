# Connect an AI assistant (MCP)

Tillhouse can let an AI assistant on your computer (Claude Code, Claude Desktop, Cursor or any
other MCP client) read three summaries: the trial balance, a profit and loss summary, and overdue
receivables. The assistant can't post, void or change anything.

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

- **Overdue receivables** (`get_overdue_aging_metrics`): what customers owed on a date, grouped as
  current, 1–30, 31–60 and 61+ days past due, with the 10 most overdue invoices. For a past date
  it shows what was open then: invoices written later are left out, and payments received later
  aren't taken off. It's the same balance as **Reports › A/R Aging**, and counts days the way
  **Preferences › Reports & Graphs** sets aging. Credit a customer hasn't used yet is shown
  beside the invoices, not subtracted inside the groups. The answer also carries the Accounts
  Receivable balance from the ledger and says when the two differ; **Accounting › Clean Up Books ›
  Subledgers vs. ledger** shows what's behind a difference.

## Keep it private

- The server only answers on this computer and refuses requests from web pages.
- Every request needs the access token. **Show** reveals it; **Regenerate** issues a new one, and
  assistants using the old token stop working until you update them.
- Tillhouse sends nothing anywhere itself, but the assistant may send what it reads to its AI
  provider.
- Click **Turn off** to stop it. It stays off until you turn it on again.
