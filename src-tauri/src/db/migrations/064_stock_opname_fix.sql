-- Migration 064: Stock Opname repair.
-- 003 created stock_opname_lines with the old columns (system_qty / counted_qty / difference) and a
-- foreign key to the unused stock_opname table, so 019's CREATE TABLE IF NOT EXISTS never replaced it
-- and every opname failed with "table stock_opname_lines has no column named expected_qty".
-- The lines table itself is rebuilt by repair_stock_opname_lines() in connection.rs (it must inspect the
-- existing columns first). Here we give the header table the sync columns and triggers its lines have.
ALTER TABLE stock_opnames ADD COLUMN deleted_at TEXT;
ALTER TABLE stock_opnames ADD COLUMN updated_at TEXT;
ALTER TABLE stock_opnames ADD COLUMN updated_by TEXT DEFAULT 'user';

CREATE TRIGGER IF NOT EXISTS trg_stock_opnames_insert
AFTER INSERT ON stock_opnames
WHEN (NEW.updated_by != 'system_sync' OR NEW.updated_by IS NULL)
BEGIN
    INSERT INTO sync_queue (id, table_name, record_id, operation, payload, branch_id)
    VALUES (lower(hex(randomblob(16))), 'stock_opnames', NEW.id, 'insert', json_object('id', NEW.id, 'branch_id', NEW.branch_id, 'status', NEW.status, 'notes', NEW.notes, 'created_by', NEW.created_by, 'created_at', NEW.created_at, 'completed_at', NEW.completed_at, 'deleted_at', NEW.deleted_at, 'updated_at', NEW.updated_at, 'updated_by', NEW.updated_by), 'global');
END;

CREATE TRIGGER IF NOT EXISTS trg_stock_opnames_update
AFTER UPDATE ON stock_opnames
WHEN (NEW.updated_by != 'system_sync' OR NEW.updated_by IS NULL)
BEGIN
    INSERT INTO sync_queue (id, table_name, record_id, operation, payload, branch_id)
    VALUES (lower(hex(randomblob(16))), 'stock_opnames', NEW.id, 'update', json_object('id', NEW.id, 'branch_id', NEW.branch_id, 'status', NEW.status, 'notes', NEW.notes, 'created_by', NEW.created_by, 'created_at', NEW.created_at, 'completed_at', NEW.completed_at, 'deleted_at', NEW.deleted_at, 'updated_at', NEW.updated_at, 'updated_by', NEW.updated_by), 'global');
END;
