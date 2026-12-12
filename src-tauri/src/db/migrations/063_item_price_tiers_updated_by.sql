-- Migration 063: item_price_tiers sync triggers (053) read NEW.updated_by, but the table was
-- created in 048 without that column. Every INSERT/UPDATE/DELETE on it therefore failed with
-- "no such column: NEW.updated_by", and the callers (save_item_price_tiers, Excel import) discard
-- the error, so quantity price tiers were never saved. Add the column like every other synced table.
ALTER TABLE item_price_tiers ADD COLUMN updated_by TEXT DEFAULT 'user';
