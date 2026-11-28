# Desktop Migration Wizard: import from QuickBooks, Quicken or GnuCash

The wizard brings in books from:

- a QuickBooks Desktop company file (`.qbw`) or backup (`.qbb`)
- a QuickBooks for Mac **2012 or earlier** company file (`.qb2012`, `.qb2011`, `.qb2010`), read
  directly (see **From QuickBooks for Mac 2012 and earlier** below)
- later QuickBooks Desktop for Mac, through a backup saved for QuickBooks for Windows (see **From
  QuickBooks Desktop for Mac** below)
- a QuickBooks Desktop that is **still installed and running** on this computer, which Tillhouse
  asks for the data itself (Preview: see
  [QuickBooks still installed: let Tillhouse export it](#quickbooks-still-installed-let-tillhouse-export-it))
- a QuickBooks **IIF export** (`.iif`)
- a Quicken **QIF export** (`.qif`), which many banks and other programs also produce
- QuickBooks **report exports** (`.csv` or `.xlsx`) from QuickBooks Desktop for Windows or Mac, or
  QuickBooks Online: the Journal (or General Ledger), with the Account Listing, contact lists and
  Item List
- the **`.zip` that QuickBooks Online's Export data makes** (see [QuickBooks Online](#quickbooks-online))
- a **GnuCash book** (`.gnucash`), saved as XML or SQLite (see **From GnuCash** below)
- a **spreadsheet you laid out yourself** (`.csv`, `.xlsx`, `.xls` or `.ods`) of customers, vendors,
  sales and purchase transactions or journal entries (see [From a spreadsheet you laid out](#from-a-spreadsheet-you-laid-out) below)

> **Read this first:** newer company files, QuickBooks for Mac 2012 files, IIF and QIF exports, report exports and GnuCash books come in as the full ledger:
> accounts, customers, vendors, items and every transaction. Some older `.qbw` files can only be
> read for invoice line amounts, which post as income against an offset account you choose.
> Always compare the result with a trial balance from the original program before posting.

## Import an IIF or QIF export

**IIF files** usually come from programs that feed QuickBooks Desktop: payment processors,
point-of-sale and payroll tools, or your accountant. QuickBooks itself exports only lists to IIF
(**File › Utilities › Export › Lists to IIF Files**), not transactions. To move QuickBooks Desktop
books, choose the `.qbw` company file or a `.qbb` backup instead.

**From Quicken:** use **File › File Export › QIF File**. Choose **All accounts**, and include
**Transactions**, **Account list** and **Category list**.

Then choose the file in the wizard, as for a company file below. Tillhouse reads it like this:

- **Accounts and categories** become accounts. Subaccounts (`Utilities:Electric`) keep their
  parent. An account the file uses but never declares gets a type from its name and how it is
  used. Check the account types in step 2.
- **IIF lists:** customers (with jobs), vendors (with tax ID and 1099 flag) and items come in.
  So do the Ship Via list (`SHIPMETH`), each customer's rep (`REP`), and custom field values
  (`CUSTFLD1`…) on customers, vendors and items. Labels come from `CUSTNAMEDICT` and
  `CUSTITEMDICT`; a value without a label comes in as *Custom field N*. Invoices and sales
  receipts keep their `REP`, `SHIPVIA` and `SHIPDATE`. Fixed % price levels (`PRICELEVEL`) come
  in too, with each customer's `PRICELEVEL` as their default level; IIF has no per-item prices, so
  a per-item level comes in with no items (standard prices) for you to fill in. The class list
  (`CLASS`, subclasses written `Parent:Child`) comes in too, and each transaction line keeps the
  class in its `CLASS` column (see [Classes](#classes)).
- **IIF transactions:** a full import makes invoices, credit memos, sales receipts, payments,
  deposits, bills, vendor credits, item receipts, bill payments, checks, card charges, card credits, transfers,
  estimates and purchase orders. Anything else posts as a journal entry. IIF doesn't record which
  invoice a payment paid, so, like QuickBooks, Tillhouse applies each payment to that customer's
  oldest open invoices, and each bill payment to that vendor's oldest open bills. A deposit is
  matched to undeposited payments of the same amount.
- **QIF transactions:** a full import makes checks (when they have a check number), expenses, card
  charges, card credits, deposits and transfers. Opening balances post against Opening Balance Equity.
  - A transfer appears in both accounts of a Quicken export; Tillhouse brings it in once.
  - A blank category goes to **Uncategorized Income** or **Uncategorized Expense**.
  - Investment accounts are skipped, because Tillhouse doesn't track securities.
- **Dates:** IIF dates are always month first. QIF dates are read month first unless a date in the
  file can only be day first (such as `25/04/2024`).
- **Lists only:** a file with lists but no transactions (such as Intuit's "Import First - List
  Declarations" IIF) imports too. Step 2 shows every account in the file. Step 3 becomes **Add lists
  to your books…**, which matches or creates the accounts, customers, vendors and items and posts
  nothing. **Reverse added lists…** deactivates what it created; **Start over…** puts back the
  books from just before the lists were added.

## From QuickBooks for Mac 2012 and earlier

QuickBooks for Mac 2010, 2011 and 2012 keep the company in one unencrypted file (`.qb2012`,
`.qb2011` or `.qb2010`), which Tillhouse reads directly. QuickBooks doesn't need to be installed.

1. Close the company in QuickBooks, or copy the file.
2. Choose the file in the wizard, as for a company file below. If your company is a folder (a
   bundle), choose the folder or any file inside it.

Tillhouse reads the file like this:

- **Accounts** keep their names, types and subaccounts (account numbers aren't brought over). A
  subaccount of a different type than its parent moves to the top level. Hidden accounts come in inactive.
  QuickBooks' non-posting Estimates, Purchase Orders and Sales Orders accounts are left out.
- **Customers and jobs, vendors and items.** Jobs become sub-customers (`Customer:Job`).
  Customers and vendors keep their company name, address, phone, email, notes and payment terms;
  vendors keep their tax ID and 1099 flag. Service, inventory, non-inventory and other charge
  items come in with their price and income account, and discount items as discount items (a
  percent discount keeps its percent). Groups come in as Tillhouse groups (see step 4).
  Subtotal, payment and sales tax items aren't added to the item list; in a full import an
  invoice's or sales receipt's subtotal and discount lines stay where they were on the form. Employees and other names appear on their
  transactions but aren't added to a list, and classes aren't imported.
- **Transactions** come in by type: invoices, sales receipts, credit memos, payments, deposits,
  bills, vendor credits, bill payments, checks, card charges, transfers, journal entries,
  estimates and purchase orders. A full import makes them Tillhouse documents, with each payment
  applied to the invoices it paid, each bill payment to its bills, and each deposit linked to the
  payments it swept, as QuickBooks recorded them. Paychecks, payroll liability and sales tax
  payments, item receipts and inventory adjustments post as journal entries. Sales orders aren't
  imported. An inventory item's cost of goods sold posts with its invoice.
- **Amounts** come over exactly. An amount that isn't a whole number of cents isn't rounded: its
  transaction is listed under **lines not read in full** for you to enter by hand. So is a
  transaction with no date.
- **Check the totals:** step 2 compares every account's total with the balance QuickBooks stored.
  Any account that doesn't match is listed above the accounts with the file's balance, the
  imported balance and the difference, and stays listed after you post, so you know which
  accounts to check against QuickBooks' balance sheet. On Intuit's two 2012 sample companies,
  every transaction balances and every account matches.

QuickBooks for Mac 2013 and later files may be encrypted. If Tillhouse says the file is
encrypted, use the steps below.

## From QuickBooks Desktop for Mac

Tillhouse can't open a later QuickBooks for Mac company file (`.qb2024`, `.qb2023` and so on) or a
Mac backup (`.qbmb`) directly, because QuickBooks encrypts them. Tillhouse never tries to decrypt
them. Save a copy for QuickBooks for Windows
instead, and import that:

1. In QuickBooks for Mac, open the company file.
2. Choose **File › Export › To QuickBooks for Windows** (or **File › Save File for Accountant**,
   which makes the same file).
3. Click **Verify** when asked. If verification fails, rebuild the company file in QuickBooks first.
4. Choose a name and location, and click **Save**.
5. When QuickBooks asks for a password, **leave both fields blank** and click **OK**. Tillhouse
   can't read a password-protected backup.
6. In Tillhouse, choose the new `.qbb` file in the wizard, as for a company file below.

Exporting to IIF from QuickBooks for Mac (**File › Export › Lists to IIF File**) brings in lists
only, not transactions, so use the Windows backup to move your books. If you can't make the
Windows backup (for example, your QuickBooks for Mac only opens files in view-only mode), export
its reports instead: see [Import QuickBooks reports](#import-quickbooks-reports).

## QuickBooks still installed: let Tillhouse export it

> **Preview.** This was built from Intuit's published interfaces and documentation, and tested
> against sample replies in Intuit's documented format. It has **not yet been tried against a
> running QuickBooks** on either platform. If it fails, export the reports yourself instead (see
> [Import QuickBooks reports](#import-quickbooks-reports)); the result is the same.

If QuickBooks Desktop still runs on this computer, Tillhouse can ask it for the open company's
data through Intuit's own public interfaces, so you don't have to export anything by hand. It
sends **read-only requests only**: nothing in QuickBooks is added, changed or deleted.

1. Open QuickBooks and your company file.
2. **On a Mac only:** choose **Reports › Accountant & Taxes › Journal**, set the dates to **All**,
   keep the Debit and Credit columns, and leave the report as the front window.
3. In Tillhouse, go to **Settings › Import & Migration** (or **File › Utilities › Import /
   Convert…**), open **QuickBooks still installed? Export from my installed QuickBooks** under step 1, and click **Export from
   QuickBooks**.
4. Answer the permission prompt (below) the first time.
5. Carry on from [2. Review what was read](#2-review-what-was-read-and-choose-accounts). The import
   is named after your company and listed as **From QuickBooks** under *Your imports*.

What Tillhouse asks for: the company name, the chart of accounts (with balances to check the
import against), customers and jobs, vendors, items, terms (Windows), classes, and a count of
invoices, bills and bill payments. The transactions come from the **Journal** report for all dates,
which holds every transaction with all its lines. Everything then goes through the same reader as
[report exports](#what-tillhouse-does-with-them), so it imports the same way.

Tillhouse compares the counts of invoices, bills and bill payments with the Journal and tells you
if they differ, which usually means the Journal didn't cover all dates. On Windows the class list
comes in, inactive classes included, and the Journal's **Class** column gives each line its class
(see [Classes](#classes)). QuickBooks for Mac's Journal window has no Class column, so there only
the class list comes in.

### QuickBooks Desktop for Mac

Tillhouse talks to QuickBooks for Mac through its AppleScript commands: `executeqbxml` for the
lists, and `reportAsText` to read the Journal report in the front window (QuickBooks for Mac
can't run reports on request). QuickBooks Desktop for Mac 2024 has both; older versions may not,
in which case Tillhouse says so and you can export the reports instead.

**The permission prompt.** The first time, macOS asks whether **Tillhouse** may control
**QuickBooks**. Click **OK**. This is macOS's Automation permission: it lets Tillhouse send
QuickBooks requests, and Tillhouse only sends read-only ones. If you clicked **Don't Allow**, open
**System Settings › Privacy & Security › Automation**, find Tillhouse, turn on QuickBooks, and try
again.

Tillhouse never opens or decrypts the QuickBooks for Mac company file itself: QuickBooks does
the reading and hands over the answers.

### QuickBooks Desktop for Windows

Tillhouse talks to QuickBooks for Windows through the **QuickBooks SDK**, Intuit's free toolkit
for apps that work with QuickBooks Desktop. It runs the same list queries plus a Journal report
query, so nothing needs to be open besides the company file.

1. Install the **QuickBooks Desktop SDK** from Intuit:
   <https://developer.intuit.com/app/developer/qbdesktop/docs/get-started/download-and-install-the-sdk>.
   The wizard tells you whether it is installed.
2. The first time, open the company file as the **Admin** user. When you click **Export from
   QuickBooks**, QuickBooks shows an **Application Certificate** window asking whether to let
   Tillhouse read this company file. Choose **Yes, whenever this QuickBooks company file is
   open**, then **Continue**.
3. If you chose **No** by mistake, or the access needs changing, use **Edit › Preferences ›
   Integrated Applications › Company Preferences** in QuickBooks.

If QuickBooks is showing a dialog, Tillhouse says so: close it and try again.

## Import QuickBooks reports

Every QuickBooks product can export its reports to Excel or CSV, so this works even when Tillhouse
can't read the company file, and needs no file decryption. Export these reports, then choose them
**all together** in step 1 (hold **⌘** or **Ctrl** to pick several, or drag them onto the box):

- the **Journal**: every transaction with all its lines. This is the one that matters.
- the **Account Listing** (QuickBooks Online: **Account List**): gives each account its type, and
  its balance, which step 2 shows next to the imported total so you can compare.
- the **Customer Contact List** and **Vendor Contact List**: addresses, phones, emails, terms, and
  vendors' tax IDs and 1099 status.
- the **Item List** (QuickBooks Online: **Product/Service List**).

Only the Journal is needed; the lists add detail. Lists can also be imported on their own.

### No QuickBooks license any more?

- **QuickBooks Desktop for Mac:** an expired copy still opens company files in **view-only mode**
  for about a year, and view-only mode can run and export reports. If yours no longer opens at all,
  install the **30-day trial of QuickBooks Desktop for Mac 2024** from Intuit, open the company file
  in it (it may ask to update a copy of the file to the 2024 format), and export the reports below.
- **QuickBooks Desktop for Windows:** an expired copy opens in a similar read-only mode; run the
  reports from there.
- **QuickBooks Online:** a cancelled subscription keeps read-only access for a year. Sign in and
  export the reports.

### QuickBooks Desktop for Windows

1. Go to **Reports › Accountant & Taxes › Journal**.
2. Click **Customize Report**. On **Display**, set **Dates** to **All**.
3. Under **Columns**, tick **Trans #**, **Type**, **Date**, **Num**, **Name**, **Memo**,
   **Account**, **Class**, **Debit** and **Credit**. Click **OK**.
4. Click **Excel › Create New Worksheet**. Choose **Create a comma separated values (.csv) file**
   (or **in a new workbook** for `.xlsx`), then click **Export** and save the file.
5. For the lists, use **Reports › List**: **Account Listing**, **Customer Contact List**, **Vendor
   Contact List** and **Item Listing**. Export each the same way. In the Vendor Contact List you can
   add the **Tax ID**, **Eligible for 1099** and **Terms** columns with **Customize Report**.

### QuickBooks Desktop for Mac

1. Go to **Reports › Accountant & Taxes › Journal**.
2. Click **Customize** (in older versions, **Options**). Set the dates to **All**.
3. Under **Columns**, tick **Trans #**, **Type**, **Date**, **Num**, **Name**, **Memo**,
   **Account**, **Class**, **Debit** and **Credit**.
4. Click **Export** on the report's toolbar (or **File › Export › Report to Excel**). Save as an
   Excel workbook (`.xlsx`) or as comma-separated values (`.csv`).
5. Export the lists from **Reports › Lists**: **Account Listing**, **Customer Contact List**,
   **Vendor Contact List** and **Item List**.

### QuickBooks Online

**The quick way: Export data.** QuickBooks Online can export its main reports and lists in one
step, as a `.zip` of Excel workbooks, and Tillhouse reads that `.zip` as it is:

1. In QuickBooks Online, click the gear (**Settings**) and choose **Export data**.
2. On the **Reports** tab, set the date range to **All dates**. Leave **Journal** and **Balance
   sheet** switched on.
3. On the **Lists** tab, leave **Customers** and **Vendors** (or **Suppliers**) switched on.
4. Click **Export to Excel**, and choose the downloaded `.zip` in step 1 of the wizard. Don't unzip it.

What Tillhouse does with the archive:

- The **Journal** gives every transaction, as below. If the archive also has the **General
  ledger**, it is left out, because it holds the same transactions.
- **Customers** and **Vendors** fill the contact lists.
- The **Balance sheet** does two jobs. Each account gets its type from the section it is listed
  under (Bank Accounts, Accounts Receivable, Credit Cards and so on), and step 2 compares each
  account's imported total with its Balance sheet balance and lists any that differ. Retained
  Earnings and Net Income are worked out by the report, so they aren't compared. If the date range
  wasn't **All dates**, expect differences: the Journal then lacks the earlier transactions.
- **Profit and loss**, **Trial balance** and **Employees** aren't needed and are skipped. Step 1
  names each file and what was done with it.
- Choose **Full import** to get invoices, bills and payments as documents. Nothing in the archive
  says which invoice a payment paid, so payments go to the customer's oldest open invoices and bill
  payments to the vendor's oldest open bills; check any customer who pays out of order.

The archive has no item list and no account list for income and expense accounts. To bring those
in too, export them one by one as described next and choose them together with the `.zip`.

**One report at a time:**

1. Go to **Reports**, search for **Journal** and open it.
2. Set **Report period** to **All Dates**.
3. Click **Customize** (or the **Columns** / **⚙ Change columns** control) and show **Date**,
   **Transaction Type**, **Num**, **Name**, **Memo/Description**, **Account**, **Class**, **Debit**
   and **Credit**. Click **Run report**.
4. Click the **Export** icon and choose **Export to Excel** (or **Export to CSV**).
5. Export the lists the same way: **Account List**, **Customer Contact List**, **Vendor Contact
   List** (add **Tax ID** and **Track 1099** under **Change columns**) and **Product/Service List**.

### If the Journal won't export: the General Ledger

The **General Ledger** (or **Transaction Detail by Account**) works too. Set the dates to **All**
and show the **Type**, **Date**, **Num**, **Name**, **Memo**, **Split**, **Debit** and **Credit**
columns (and **Trans #** where QuickBooks offers it). It lists each line under its account, so
Tillhouse rebuilds each transaction by pairing its lines through the **Split** column. A line it
can't pair is listed as not read completely and isn't posted. Use either the Journal or the
General Ledger, not both: each holds every transaction.

### What Tillhouse does with them

- **Finding the data:** the title rows, blank and spacer columns, account headings, total rows and
  the footer are skipped. Columns are found by their heading, whatever the product calls them, in
  any order. Step 1 says which product and report each file was read as. A file that isn't one of
  these reports is refused, with the reason.
- **Amounts** come only from the **Debit** and **Credit** columns, as written: `1,234.56`,
  `(45.00)` and `-$0.29` all read. A report with only an **Amount** column is refused, because
  that column's sign depends on the account. An amount that doesn't read is never guessed: its
  transaction is listed as not read completely, and isn't posted.
- **Dates:** Excel dates, Excel serial numbers and text dates all read. Text dates are month first
  unless a date in the file can only be day first (such as `25/04/2024`).
- **Transactions:** QuickBooks Desktop's **Trans #** groups the lines. QuickBooks Online has no
  transaction number, so lines with the same date, type and number make one transaction until its
  debits equal its credits. A transaction that doesn't balance is listed and not posted.
- **Account types** come from the Account Listing. Without it, each account gets a type from its
  name and how it's used, as for IIF. Check the types in step 2.
- **Full import:** invoices, payments, sales receipts, credit memos, bills, vendor credits, bill
  payments, checks, expenses, card charges, card credits, deposits and transfers become Tillhouse
  documents, as for IIF. General journal entries and anything else post as journal entries. The
  reports don't say which invoice a payment paid, so payments apply to the customer's oldest open
  invoices, bill payments to the vendor's oldest open bills, and deposits to undeposited payments of
  the same amount.
- **Classes:** when the report has a **Class** column, each line keeps its class, and the classes
  are added when you post (see [Classes](#classes)).
- **Several journals** (one per year, say) can be chosen together. With **Trans #**, a transaction
  in two of them is read once; without it, make sure their dates don't overlap.

## From GnuCash

Choose the book itself, the `.gnucash` file you open in GnuCash. Tillhouse reads both kinds of
book: the default compressed XML file, and a book saved as SQLite (**File › Save As…** with
**Data Format** set to `sqlite3`). The file is only read, so it can stay open in GnuCash, though
it's best to close GnuCash first so that your last changes are saved. GnuCash's dated backups
(`Books.gnucash.20240101120000.gnucash`) are books too, if you need an earlier state. The `.log`
files aren't needed.

Tillhouse reads the book like this:

- **Accounts** keep their GnuCash paths (`Expenses:Auto:Fuel`). Bank and cash accounts become bank
  accounts; Asset, Credit Card, Liability, Equity, Income, Expense, A/Receivable and A/Payable
  accounts become the matching Tillhouse types; trading accounts become equity accounts, as GnuCash
  shows them. Hidden accounts come in inactive.
  - **Placeholders** (such as the top-level `Assets` or `Expenses`) become ordinary parent accounts.
  - In Tillhouse a subaccount has its parent's type, so an account whose type differs from its
    parent's moves to the top level. For example, `Assets:Current Assets:Checking Account` (a bank
    account under an asset account) becomes the top-level bank account `Checking Account`. Step 2
    still shows its full GnuCash path.
- **Amounts** come over exactly. GnuCash stores each amount as a fraction. One that isn't a whole
  number of cents (such as `1.005`) isn't rounded: its transaction is listed under **lines not read
  in full**, with the amount, for you to enter by hand.
- **Currencies.** The home currency is the one most of the book's transactions use. Tillhouse
  books every amount in that currency:
  - A transaction in the home currency uses its home-currency amounts, even for an account kept in
    another currency. Those accounts hold home-currency amounts in Tillhouse.
  - A transaction in another currency uses the amounts its home-currency accounts received or paid
    (GnuCash's *amount* rather than its *value*). A line in an account kept in another currency
    then has no home-currency amount, so the transaction is listed rather than converted at a
    guessed rate.
  - Exchange rates and stock prices from the price database aren't imported.
- **Investments.** Stock and mutual fund accounts are skipped, because Tillhouse doesn't track
  securities. A transaction that touches one is listed with its other lines (usually the bank
  side), so you can enter the cash movement yourself.
- **Customers, vendors and jobs** come in with their billing address, phone, email, notes and
  payment terms. A customer's jobs become sub-customers (`Customer:Job`). Employees aren't imported.
- **Business documents.** A full import makes:
  - invoices and bills, with their line items (quantity and price) when the entries add up to what
    GnuCash posted, and one line per account otherwise;
  - credit memos from customer credit notes, applied to the invoices GnuCash linked them to;
  - vendor credits from vendor credit notes;
  - payments and bill payments, applied to the invoices and bills GnuCash applied them to;
  - checks (transactions with a check number), withdrawals, deposits, card charges and transfers.

  Anything else posts as a journal entry, as do expense vouchers and opening balances. An unposted
  (draft) invoice or bill posts nothing in GnuCash, so it isn't imported.
- **Not imported:** scheduled transactions, budgets, the price database, reconciliation status,
  tax tables and employees.
- **Dates:** GnuCash stores each date as a time of day in UTC. Tillhouse takes the calendar date
  you saw in GnuCash, including for older books that stored midnight in your time zone.

## From a spreadsheet you laid out

Kept your customers, vendors, sales, bills or adjusting entries in a spreadsheet? Under step 1, open
**From a spreadsheet you laid out**.

1. Choose what the sheet holds under **The sheet holds**: customers or vendors; invoices, sales
   receipts, credit memos or deposits; bills, bill credits, checks, credit card charges or credit
   card credits; or journal entries. One sheet holds one kind. No sheet yet? Click **Download the …
   template**: a CSV whose columns are Tillhouse's field names, with an example to replace.
2. Click **Choose a spreadsheet…** and pick the file (`.csv`, `.xlsx`, `.xls` or `.ods`; the first
   sheet of a workbook is read). The first row with two or more filled cells is taken as the
   headings; blank rows are skipped.
3. Check the matching: each Tillhouse field shows the column Tillhouse picked for it from the
   headings (ignoring case and punctuation, so "E-mail", "Inv #" or "Qty" match) and that column's
   first value. Change any of them, or choose **Not in the sheet**.

   | The sheet holds | Fields (required ones first) |
   |---|---|
   | Customers | **Name**; Company, Email, Phone, Billing address, Terms (such as Net 30), Notes, Active (yes or no) |
   | Vendors | **Name**; Company, Email, Phone, Address, Terms, Tax ID, 1099 (yes or no), Notes, Active |
   | Invoices | **Invoice no.**, **Date**, **Customer**, **Income account**; Due date, Sales tax, Discount, Item, Description, Quantity, Rate, Amount, Memo |
   | Sales receipts | **Date**, **Income account**; Receipt no., Customer, Deposit to (Undeposited Funds when empty), Payment method, Sales tax, Discount, the line columns |
   | Credit memos | **Credit no.**, **Date**, **Customer**, **Income account**; the line columns |
   | Deposits | **Date**, **Bank account**, **From account**; Deposit no., the line columns |
   | Bills | **Date**, **Vendor**, **Expense account**; Bill no., Due date, the line columns |
   | Bill credits | **Date**, **Vendor**, **Expense account**; Credit no., the line columns |
   | Checks | **Date**, **Bank account**, **Expense account**; Check no., Payee, the line columns |
   | Credit card charges or credits | **Date**, **Card account**, **Expense account**; Ref no., Payee, the line columns |
   | Journal entries | **Entry no.**, **Date**, **Account**, and **Debit** or **Credit** on each row; Memo, Name |
   | Customer payments | **Date**, **Customer**, **Invoice no.**, **Amount**; Deposit to (Undeposited Funds when empty), Payment method, Reference no. |
   | Bill payments | **Date**, **Vendor**, **Bill no.**, **Amount**, **Pay from** (a bank or credit card account); Check no. |

   **Sales tax** and **Discount** on an invoice or sales receipt are for the whole document: give
   them on any of its rows (rows that give them must agree). The discount comes off the lines and
   the tax goes on top; in the review they post to *Sales Tax Payable* and *Discounts Given*,
   which you match to your own accounts.

   On a transaction, each row is a line, and every line needs an **Amount**, or a Quantity and
   Rate. Say whether dates like 03/04/2026 are month first or day first, or leave Tillhouse to
   work it out from the dates in the sheet. Dates written 2026-03-04 and Excel date cells always
   read.
4. Click **Check the rows**. Tillhouse reads every row and lists each one that would fail, by its
   row number in the spreadsheet: a required value missing, a date or amount that doesn't read, a
   name that appears twice, an amount that isn't the quantity times the rate, rows of one
   transaction that name a different customer, vendor, date or account, a journal row with both a
   debit and a credit, or a journal entry whose debits don't equal its credits. Nothing is staged
   while any row has a problem: fix the file (or the matching), save it, and check again.
5. When every row reads, click **Continue to the review**. The sheet is staged like any other
   import and continues at step 2 below.

Rows with the same number are one transaction, one line per row, in the order of the sheet; a row
without a number (where the number isn't required) is a transaction of its own. Each line posts to
the account its row names; an account Tillhouse doesn't have yet is listed in step 2 to match to
one of yours or create. A customer, vendor or payee who isn't in your books yet is added with the
import (a payee as a vendor). In a **Full import**, invoices, sales receipts, credit memos,
deposits, bills, bill credits, checks and card charges and credits become those Tillhouse
documents, with the sales tax and discount on their invoices and sales receipts; journal entries
post as journal entries.

### Payments from a spreadsheet

A **Customer payments** or **Bill payments** sheet pays invoices and bills that are already in
your books, so it skips the review. Each row names the invoice number (or the vendor's bill number)
it pays and the amount. **Check the rows** also checks every row against your books: the invoice
or bill must be there, be that customer's or vendor's, be open, be in your home currency, and have
enough left to pay once the sheet's earlier rows for it are counted; the deposit or payment account
must be a bank (or Undeposited Funds, or a credit card for bill payments). When every row passes,
**Post payments** records them all at once, as Receive Payments and Pay Bills would. If anything
fails, nothing is posted. A payment in a foreign currency needs its exchange rate, so enter it in
Receive Payments instead.

## Payroll from a payroll service

Tillhouse doesn't run payroll; your payroll service pays your people and files the taxes. To get
each payroll into your books, export it from the service as a journal (most call it a journal entry
or general ledger report) as a .csv or Excel file, then under step 1 open **Payroll: a payroll
service's journal export** and click **Choose a payroll export…**.

1. **Columns.** Tillhouse matches the file's columns from their headings: **Date** and
   **Account** are required, with **Debit** and **Credit** columns or one signed **Amount**
   (positive is a debit). **Entry** (a payroll ID, check date or batch) says which rows belong
   together; without it, rows on the same date make one entry. **Memo** goes on each line. Change
   any match in the table, and say whether dates are month or day first if the file can't tell.
2. **Accounts.** Each account name in the file is matched to one of yours: the account you chose
   for it last time, or an account with the same name or number. Choose an account for any that
   isn't matched. Your choices are remembered for the next payroll.
3. **Check.** Every entry is shown with its lines and totals. Rows with a bad date or amount, and
   entries whose debits and credits differ, are listed as problems; summary rows with no date (like
   a Total row) are skipped.
4. **Post.** **Post N entries** (Admins only, like other imports) posts them all as journal entries, or none if anything is wrong
   (for example a date in a closed period). The same file can't be posted twice; to redo an
   import, void its entries in the journal, then import the file again.

Past imports are listed under the button, with how many of their entries have been voided.

## 1. Choose a file

1. Go to **Settings › Import & Migration** in the sidebar, or choose **File › Utilities ›
   Import / Convert…**. Only an Admin sees it.
2. Click **Choose a file…**, or drag the file onto the box. For report exports, choose the report
   and its lists together.
3. Wait while the progress bar works through the file; large files take a few minutes. Keep
   Tillhouse open. The file is only read, never changed, and nothing is added to your books yet.

To bring in a different file later, click **Import another file**.

If QuickBooks Desktop is still running on this computer, you can open **QuickBooks still
installed? Export from my installed QuickBooks** below the file box instead: see
[QuickBooks still installed: let Tillhouse export it](#quickbooks-still-installed-let-tillhouse-export-it).

## 2. Review what was read and choose accounts

1. Check the figures: **Transactions**, **Lines**, **Dates**, **Accounts used** and **Balances
   matching the file**. Each account's **Read** balance should equal **File's balance**; a
   difference is shown in red.
2. If the heading says some lines were **not read in full**, open it. Each line is marked
   **Recovered**, **No amount** or **Not read**. Only **Not read** lines can leave something out; if
   their transaction is listed, enter it by hand after posting. Transactions listed as **could not
   be read completely** are never posted. If some **amounts were not in whole cents**, open that
   list too: a few company files store amounts with a fraction of a cent, and Tillhouse keeps money
   in whole cents, so each such stored balance counts as zero and each such line or applied payment
   is left out. Check them in the original books.
3. For each source account, choose a Tillhouse account under **Post to this Tillhouse account**.
   Or click **Match existing accounts and create the rest** to map by name and create what's missing.
   Every account must have a Tillhouse account before you can post.
4. If the file has customers, vendors and items, click **Bring in customers, vendors and items**
   (**…, items and classes** when it has classes). It matches existing records by name and adds
   the rest; classes are added as described under [Classes](#classes). Price levels come in with them (a
   level with the same name as one you already have is left as it is), and the customers it adds
   get their default price level. Each level it creates is recorded in the audit trail. Item
   groups from a company file come in too, with their items in order, their quantities, and
   whether printed forms list the items. An item the group lists without a quantity (one you type
   on the form) comes in at quantity 1, since a Tillhouse group needs one; check those groups
   after the import. A group with the same name as one you already have is
   left as it is. A discount or percent charge in a group is left out of it, since a Tillhouse
   group can't hold one; the summary says how many items were left out of groups. A group whose name an item already has, or none of whose items came in,
   is not added; the summary counts them.

## 3. Post to your books

1. Choose how to bring in the transactions:
   - **Full import** (recommended when the file has sales documents) makes Tillhouse invoices,
     credit memos, sales receipts, payments, deposits, bills, bill payments, checks, card charges, card credits,
     transfers, estimates and purchase orders, so open invoices and bills, customer and vendor
     balances, and A/R and A/P aging carry over. Anything that can't be a document posts as a
     journal entry and is listed under **not brought in as Tillhouse documents**. A deposit that
     moved payments out of Undeposited Funds into an account that isn't a bank (receipts written
     off to an expense, say) comes in as a transfer out of Undeposited Funds: its payments no longer
     wait to be deposited, and voiding the transfer puts them back.
   - **Journal import** turns every transaction into one journal entry. Account balances are the
     same, but invoices and payments aren't recreated.
2. Click **Bring in … transactions…** (Full) or **Post … entries…** (Journal), check the count in the
   confirmation, and confirm.
3. Compare the account balances with a trial balance from the original program.

### What a company file brings over

A QuickBooks Desktop company file (`.qbw`), backup (`.qbb`) or portable file (`.qbm`) read as a
full ledger brings, besides accounts, customers, vendors, items and classes:

- **Payroll.** Paychecks and payroll liability payments come in, so your payroll expense and
  liability accounts match the original books. Tillhouse doesn't run payroll itself.
- **Cost of goods sold.** An invoice or sales receipt that sold inventory brings the cost of what it
  sold, moved from Inventory Asset to Cost of Goods Sold as the original program recorded it.
- **Inventory adjustments**, and the cost changes a bill made to stock already sold, come in, so
  Inventory Asset and Cost of Goods Sold match the file.
- **Quantities on hand.** In a full import, each inventory part and assembly the file tracks is
  tracked in Tillhouse too, with the quantity and value its purchases, sales, adjustments and
  assembly builds gave it, so it starts with the quantity and value the original program's stock
  status report shows. Each change is a stock movement on the transaction that made it, so
  voiding an imported invoice or bill later puts its stock back. An assembly build comes in as an
  entry whose lines move value within Inventory Asset; a pending build moves nothing, as in the
  original program. A journal import doesn't track stock.
- **Items whose quantity doesn't match** the file are listed in step 2, before and after you post,
  with the file's quantity and value, the imported ones and why they differ: a transaction that
  could not be read completely, an item Tillhouse already tracked before the import (its stock is
  left as it was), or an inventory account that isn't an Other Current Asset account. Correct them
  with [Count and correct stock](inventory.md#count-and-correct-stock).
- **Discounts and subtotals.** The file's discount items become Tillhouse discount items (a percent
  discount keeps its percent). In a full import, an invoice's or sales receipt's subtotal and
  discount lines stay where they were on the form, rather than one amount off the whole form.
  Subtotal, payment and sales tax items are not added to your item list as things to sell.
- **Item groups** come in as Tillhouse groups with their items in order, when you bring in
  customers, vendors and items (step 2 below).
- **Deposits split between accounts.** A deposit that went partly into one bank account and partly
  into another comes in as a deposit into the account that got the most, with the rest shown as
  taken out of it. Its payments are marked deposited, so Make Deposits doesn't list them again.

If an account's imported balance still differs from the balance the file stored, step 2 lists it
with the file's balance, the imported balance and the difference, before and after you post.

### Classes

When the file has classes, posting brings them in, in either kind of import. A QuickBooks Desktop
company file (`.qbw`) or backup (`.qbb`) brings its class list and each line's class; so do IIF
files, report exports with a **Class** column, and QuickBooks still installed on Windows.

- Each class matches a Tillhouse class with the same name (ignoring capitals) under the same
  parent, or is created. Subclasses keep their parent: `Construction:Remodel` comes in as
  **Remodel** under **Construction**.
- Every line keeps its class, on the journal entry and, in a full import, on the invoice, bill,
  check or deposit line too. **Profit & Loss by Class** then shows the same split as before.
- Classes hidden in the original program come in inactive. They stay on the lines that use them.
- **Track classes on transactions** (Settings › Preferences Console › Accounting › Class tracking)
  turns on, and the message after posting says so. Step 2 shows how many classes the file has.

**Reverse posted entries…** or **Reverse added lists…** makes the classes the import created
inactive. **Start over…** removes them with everything else.

### Older files that only yield invoice lines

Some older `.qbw` files can't be read as a full ledger. For these the wizard finds invoice line
amounts only, not accounts, customers or payments, and steps 2 and 3 change:

1. In step 2, check **Invoices**, **Invoice lines**, **Total**, **Dates** and **Ignored**. Ignored
   lines are matches outside invoice tables, or amounts that couldn't be decoded.
2. Under **Post to this Tillhouse income account**, choose an account for each line type, or click
   **Create an income account for each**.
3. In step 3, keep **Opening Balance Equity** under **Balance each invoice against** unless your
   accountant says otherwise. The file has no customer payments, so these sales shouldn't sit in
   Accounts Receivable.
4. Optionally set a **Date for invoices without one**; leave it blank to skip them.
5. Click **Post … entries…**, check the count and total in the confirmation, and confirm.

## Undo or tidy up

Every import is listed under **Your imports**:

- **Open** continues an import you haven't posted yet, or reviews one you have.
- **Start over…** puts your books back to the copy saved just before the import was posted. It is
  the way to undo a **Full import**. If no copy was saved, the button is disabled; use **Reverse
  posted entries…** instead where it is offered.
- **Reverse posted entries…** voids everything a journal or invoice-line import posted and
  deactivates the accounts it created, returning your balances to where they were.
- **Delete import** removes the import's staged lines. Your books aren't affected. An import with
  posted entries must be undone first (**Start over…** or **Reverse posted entries…**).
