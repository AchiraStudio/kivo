# Kivo MCP — usage instructions

Kivo is a point-of-sale / inventory / accounting app for Indonesian retail and pharmacy shops.
This MCP server runs inside the Kivo desktop app and reads/writes the shop's local database.
Read this once before using the tools; it explains the business rules the tool schemas cannot.

## Conventions

- **Currency:** Indonesian Rupiah (IDR). All money fields (`price`, `cost_price`, `wholesale_price`,
  `unit_cost`, `amount`, ...) are plain numbers in rupiah, no thousand separators, no currency symbol.
  Prices are normally whole rupiah; use `round_to` (e.g. 100 or 500) when scaling prices in bulk.
- **Dates:** `YYYY-MM-DD`. Timestamps returned by the app are UTC `YYYY-MM-DD HH:MM:SS`.
- **IDs:** every entity has an opaque string `id`. Always take IDs from a prior `search_items` /
  `get_*` call; never invent them.
- **Branch:** `branch_id` defaults to `branch_001` (the only branch in a normal single-shop setup).
- **Names:** category and brand names are stored UPPERCASE. Matching by name is case-insensitive.
  `add_item` / `update_item` auto-create a missing category/brand from `category_name` / `brand_name`.
- **Language:** shop data (item names, notes, categories) is mostly Indonesian. Keep the user's wording.

## Items, units and prices

An item has one **base unit** (`base_unit_id`, e.g. Pcs) and optionally more units with a `conversion`
factor to the base unit (e.g. Box = 12). Prices live in three places:

| Field | Meaning |
| --- | --- |
| `price` | Retail price of the **base unit**, tier `regular` (row in `item_prices`). |
| `prices[]` (in `get_item_detail`) | Every unit price: one row per `unit_id` × `customer_tier` (`regular`, `member`, `vip`). |
| `wholesale_price` | One flat wholesale price on the item (harga grosir). |
| `price_tiers[]` | Quantity price breaks: `{ tier_level, max_qty, price }`, evaluated from the lowest `max_qty`. Always an array (empty = none), in both `search_items` and `get_item_detail`. |
| `cost_price` | Manually maintained reference cost (HPP modal) stored on the item. |
| `avg_hpp` | Effective cost used by reports: the latest positive HPP recorded in the stock ledger (set by purchases / `receive_goods_direct`), falling back to `cost_price`, then 0. |

`update_item(cost_price=...)` changes the reference cost only; it does **not** rewrite ledger history,
so `avg_hpp` can legitimately differ from `cost_price`. To record a real purchase cost use
`receive_goods_direct`.

`current_stock` is the sum of the whole stock ledger for the item (all branches), expressed in the
**base unit**. Stock is never edited directly on the item: use `adjust_stock` (single delta) or
`bulk_stock_opname` (set exact counts).

## Reading items efficiently

- `search_items` is paginated (`page`, `per_page` ≤ 100). Check `total_pages` rather than guessing.
- Pass `compact: true` for a slim row (`id, sku, name, barcode, category_name, base_unit_id,
  base_unit_name, price, wholesale_price, cost_price, avg_hpp, current_stock, min_stock`), or
  `fields: [...]` for an exact projection. Prefer these for bulk listings (price or stock checks).
- `image_blob` is never returned over MCP.
- Filters: `search` (name/SKU/barcode/generic name), `category_name`, `brand_name`, `sort_by`
  (`name`, `sku`, `price`, `category`), `sort_order` (`asc`/`desc`), `include_inactive`.

## Changing items

- `update_item` changes one item. Besides the scalar fields it can also change:
  - `units`: add a unit or edit one (`unit_id` or `unit_name`, `conversion`, `barcode`, optional regular `price`).
    The base unit's conversion is fixed at 1 and units cannot be deleted over MCP.
  - `unit_prices`: `[{ unit, customer_tier, price }]` — `unit` is a unit id or name (default: base unit),
    `customer_tier` is `regular` (default), `member` or `vip`. Upserts one row per unit × tier.
  - `price_tiers`: `[{ max_qty, price }]` quantity breaks. This **replaces** the item's whole tier list;
    send `[]` to clear it. Optional `price_tiers_unit` (unit id or name) binds the tiers to a unit.
  - `is_active`: `false` deactivates (same as `delete_item`), `true` reactivates.
  - It never changes stock.
- `bulk_update_items` changes many items in one call. Two modes:
  1. `updates: [{ item_id, ...same fields as update_item }]` (max 2000) — explicit per-item values.
     Items are applied one by one: a failing entry is reported in `errors` and does not stop the others.
  2. `filter` + `adjust` — rule-based and **atomic** (a single transaction: everything or nothing).
     `filter`: `item_ids`, `search`, `category_name`, `brand_name`, or `all: true`
     (one of them is mandatory so a mass change is never accidental).
     `adjust`: `fields` (any of `price`, `wholesale_price`, `cost_price`, `unit_prices`, `price_tiers`;
     default `["price"]`), then `multiplier` and/or `add` (`new = old × multiplier + add`), and
     `round_to` (round to the nearest multiple, e.g. 500). Fields whose current value is 0/unset are skipped.
  - **Always run with `dry_run: true` first** and show the user the preview (`sample`, counts) before
    running it for real. In rule mode a dry run executes the exact same code in a transaction and rolls
    it back; in `updates` mode it lists the field-level differences without writing.
- Deleting is soft: `delete_item` only deactivates; history (sales, ledger) stays intact.
- `delete_category` / `delete_brand` refuse to delete anything still used by an item (or, for
  categories, still having sub-categories). Re-assign the items first.

## Master data & purchasing

- Suppliers / customers / accounts / promos are edited with `update_*`; suppliers and customers are
  archived with `set_supplier_active` / `set_customer_active` (never hard-deleted).
- `create_purchase_order` creates a PO with status `sent` (no stock change). `update_purchase_order`
  edits a PO that is still `draft`/`sent` and has nothing received; `cancel_purchase_order` cancels it.
  Stock only moves when goods are received (`receive_goods_direct`).
- Accounting: `record_cash_in` / `record_cash_out` create balanced journals against a cash account.
  Chart-of-accounts changes: `create_account`, `update_account` (system accounts cannot change type).
  Accounts, users, permissions, sales deletion and database administration are deliberately not
  deletable/administrable over MCP.

## Good practice for agents

1. Resolve names to IDs with a read tool first; confirm ambiguous matches with the user.
2. For anything touching many rows, preview (`dry_run`), summarise, then execute.
3. Report what actually changed from the tool result (`changed`, `errors`), not what you intended.
4. Money and stock are real shop data: don't "test" write tools against live items.
