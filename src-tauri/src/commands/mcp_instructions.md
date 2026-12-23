# Kivo MCP — usage guide for AI agents

Kivo is a point-of-sale / inventory / accounting app (Indonesian retail, pharmacy-friendly).
This file is returned as the `instructions` field of the MCP `initialize` response and is
also readable as the resource `kivo://docs/instructions`.

## Conventions
- **Currency**: Indonesian Rupiah (IDR). All money values are plain numbers in rupiah, no
  decimals needed, no thousands separators. `price: 15000` means Rp 15.000.
- **Branch**: every branch-aware tool takes `branch_id` (default `branch_001`).
- **Dates**: `YYYY-MM-DD`. Reports filter on the calendar date of the sale.
- **IDs**: opaque strings. Look them up with `search_items`, `get_categories`, etc.
- **Units**: each item has one base unit (`base_unit_id`, usually "Pcs") and optional larger
  units with a `conversion` factor. Stock is tracked in the base unit. When a tool takes
  `unit_id` and you omit it, the base unit is used.

## Money fields on an item
| Field | Meaning |
|---|---|
| `price` | Retail price of the base unit (`item_prices`, tier `regular`). |
| `wholesale_price` | Wholesale price (harga grosir), stored on the item. |
| `cost_price` | The cost typed/imported on the item (modal). Updated after purchases. |
| `avg_hpp` | Cost actually used for COGS: latest costed stock-ledger entry, falling back to `cost_price`. **Read-only** — change it by receiving goods, not by editing. |
| `price_tiers` | Quantity-break prices `[{tier_level, max_qty, price, unit_id}]`. Always an array (never null). |

`margin % = (price - cost) / price * 100`; `markup % = (price - cost) / cost * 100`.

## Choosing the right tool
- Find things: `search_items` (use `fields` to keep payloads small), `get_item_detail`.
- Change ONE item: `update_item` (also handles `unit_prices` — pass `price: null` or `delete: true` to remove a member/vip tier price — and `price_tiers`).
- Change MANY items: `bulk_update_items`. **Always run with `dry_run: true` first** for
  `adjust` operations, show the preview to the user, then repeat with `dry_run: false`.
- Sales & receipts: `get_sales` lists headers, `get_sale_detail` returns line items and HPP per sale
  (accepts `sale_id` or `transaction_no`), `reprint_receipt` prints a completed receipt to the store
  printer, and `correct_sale_hpp` fixes HPP on completed sale lines (also updating stock ledger and
  COGS journal entries).
- Stock: `adjust_stock` for one correction, `bulk_stock_opname` for a counted inventory,
  `receive_goods_direct` for supplier deliveries (this also updates cost).
- Documents on PC: `get_file_content` reads Excel (`.xlsx`, `.xls`, `.ods`), PDF text, Word (`.docx`),
  PowerPoint (`.pptx`), HTML, CSV, JSON, and plain-text files by path. For scanned/image PDFs or images,
  use your native visual file-reading tool (`Read` / `read_file`) on the same path.
- Analysis: `get_margin_report`, `get_reorder_suggestions`, `get_dead_stock`,
  `get_abc_analysis`, `get_data_quality_report`, plus the `get_sales_*` / `get_profit_loss` tools.
- Buying from suppliers: `get_supplier_price_comparison` (who is cheapest per item) and `get_purchase_history`
  (received invoices line by line). Both include goods received without a PO; `get_purchase_orders` lists
  only orders, so an empty result there does not mean nothing was bought.

## Reporting problems to the developers
- `report_issue` files a `bug`, `feature` or `fix` report. It needs no approval, and works on read-only connections.
- File one when a Kivo tool keeps failing or returns something wrong, when data changed that should not
  have, when the user reports a problem, or when the user wants something Kivo cannot do.
- Put what was done, what happened, what was expected and the error text in `details`. Leave out customer
  names, phone numbers and passwords.
- Never say something was reported unless the call succeeded. Its `delivery` field says whether it can be
  sent; repeat that to the user.
- `list_reports` shows what was already filed and whether the developers received it.

## Rules and limits
- `update_item`/`bulk_update_items` cannot change `avg_hpp`, stock quantity, or the
  `base unit`. Use stock tools for quantity.
- `delete_item` is a soft delete (deactivates). `delete_category` / `delete_brand` fail if
  in use; they never delete items.
- `delete_sale` cancels (voids) a receipt for good and returns its stock. Use it only when the user asks,
  find the `sale_id` with `get_sales`, and delete one sale per call. The user approves each one.
- Owner/sysadmin/user-admin, cloud-config and database-reset operations are blocked over MCP.
- Large listings: there are no row or character caps; omit `per_page`/`limit` (or pass `0`) to get all rows, or pass `per_page`/`limit`/`fields` when you only want a subset. Counts come back in `total`.
- Write tools trigger a UI refresh; there is no need to poll.
- There is no `update_purchase_order`: cancel (`cancel_purchase_order`) and recreate instead.
