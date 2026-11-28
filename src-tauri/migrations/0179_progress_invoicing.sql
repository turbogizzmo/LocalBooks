-- Progress invoicing (gap C3): an estimate invoiced in several invoices.
--
-- One row per estimate line per invoice: the quantity and amount that invoice took from the line.
-- A row counts while its invoice is not voided, so voiding an invoice gives its part back to the
-- estimate without anything being rewritten. An estimate invoiced whole keeps using
-- estimates.converted_to_invoice_id; the two ways don't mix (see the last trigger).

CREATE TABLE estimate_progress (
    id                INTEGER PRIMARY KEY,
    estimate_line_id  INTEGER NOT NULL REFERENCES estimate_lines (id) ON DELETE RESTRICT,
    invoice_id        INTEGER NOT NULL REFERENCES invoices (id) ON DELETE RESTRICT,
    -- Scaled by 10,000, like the line's own quantity.
    quantity_e4       INTEGER NOT NULL CHECK (quantity_e4 BETWEEN 1 AND 10000000000000),
    -- What the invoice billed for it, before tax.
    amount_cents      INTEGER NOT NULL CHECK (amount_cents BETWEEN 1 AND 100000000000000),
    created_at        TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (estimate_line_id, invoice_id)
) STRICT;

CREATE INDEX ix_estimate_progress_invoice ON estimate_progress (invoice_id);

CREATE TRIGGER trg_estimate_progress_immutable
BEFORE UPDATE ON estimate_progress
BEGIN
    SELECT RAISE(ABORT, 'EST_PROGRESS_IMMUTABLE: a progress invoice link cannot be changed; void the invoice instead');
END;

-- The parts of a line never add up to more than the line.
CREATE TRIGGER trg_estimate_progress_within_line
BEFORE INSERT ON estimate_progress
WHEN NEW.quantity_e4 + COALESCE((SELECT SUM(p.quantity_e4) FROM estimate_progress p JOIN invoices i ON i.id = p.invoice_id
                                 WHERE p.estimate_line_id = NEW.estimate_line_id AND i.is_voided = 0), 0)
     > (SELECT quantity_e4 FROM estimate_lines WHERE id = NEW.estimate_line_id)
BEGIN
    SELECT RAISE(ABORT, 'EST_OVER_INVOICED: this would invoice more of an estimate line than the estimate has');
END;

-- A progress invoice is for the estimate's own customer and is a posted invoice.
CREATE TRIGGER trg_estimate_progress_same_customer
BEFORE INSERT ON estimate_progress
WHEN NOT EXISTS (SELECT 1 FROM invoices i
                 JOIN estimate_lines l ON l.id = NEW.estimate_line_id
                 JOIN estimates e ON e.id = l.estimate_id
                 WHERE i.id = NEW.invoice_id AND i.customer_id = e.customer_id AND i.status <> 'DRAFT' AND e.status IN ('PENDING', 'ACCEPTED'))
BEGIN
    SELECT RAISE(ABORT, 'EST_PROGRESS_MISMATCH: a progress invoice must be a posted invoice for the customer of an open estimate');
END;

-- An estimate with a live progress invoice is finished with more progress invoices: it can't be
-- converted whole or rejected.
CREATE TRIGGER trg_estimate_progress_blocks_status
BEFORE UPDATE OF status ON estimates
WHEN NEW.status IN ('CONVERTED', 'REJECTED') AND OLD.status <> NEW.status
 AND EXISTS (SELECT 1 FROM estimate_progress p
             JOIN estimate_lines l ON l.id = p.estimate_line_id
             JOIN invoices i ON i.id = p.invoice_id
             WHERE l.estimate_id = NEW.id AND i.is_voided = 0)
BEGIN
    SELECT RAISE(ABORT, 'EST_PROGRESS: this estimate is being invoiced in parts; invoice the rest with a progress invoice');
END;
