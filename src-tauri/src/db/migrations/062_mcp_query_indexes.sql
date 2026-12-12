-- Migration 062: indexes for the per-item stock / HPP / sales-velocity subqueries.
-- item list, MCP search_items and the analytics tools all look up the latest costed
-- ledger row and the stock balance of every item; (item_id, created_at) lets SQLite
-- walk those without sorting the whole ledger of each item.
CREATE INDEX IF NOT EXISTS idx_stock_ledger_item_created ON stock_ledger(item_id, created_at);
CREATE INDEX IF NOT EXISTS idx_stock_ledger_item_branch ON stock_ledger(item_id, branch_id);
CREATE INDEX IF NOT EXISTS idx_stock_ledger_source_created ON stock_ledger(source_type, created_at);
CREATE INDEX IF NOT EXISTS idx_sale_lines_item ON sale_lines(item_id);
CREATE INDEX IF NOT EXISTS idx_sale_lines_sale ON sale_lines(sale_id);
