-- Migration 062
-- 1) Indexes for the per-item HPP / stock subqueries used by item listings.
--    HPP lookup: latest ledger row with an hpp_value for an item (ORDER BY created_at DESC LIMIT 1).
CREATE INDEX IF NOT EXISTS idx_stock_ledger_item_created ON stock_ledger(item_id, created_at);
--    Stock sum: covering index so SUM(qty_change) per item never touches the table rows.
CREATE INDEX IF NOT EXISTS idx_stock_ledger_item_dir_qty ON stock_ledger(item_id, direction, qty_change);

-- 2) The sync triggers from migration 053 read NEW.updated_by on item_price_tiers, but migration 048
--    never created that column, so every INSERT/UPDATE/DELETE on the table failed with
--    "no such column: NEW.updated_by" and quantity price tiers could not be saved.
ALTER TABLE item_price_tiers ADD COLUMN updated_by TEXT DEFAULT 'user';
