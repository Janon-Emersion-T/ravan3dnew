# Shop, collection orders and catalog customization

## Application and database

The Axum application serves static storefront and administrator pages and PostgreSQL-backed JSON APIs. It shares the existing verified customer sessions, staff permissions and audit log. Storefront quantities, prices, availability and quote estimates are calculated on the server. Currency values are integer CAD cents. The product dimensions and weights used here are millimetres and grams.

`database::connect` applies the embedded SQLx migrations before serving requests. Migrations 0004–0008 add catalog variants, an authenticated cart, cash-on-collection orders, customization requests and public GLB previews. Variant overrides are resolved with `catalog_resolved_variants`. A shared catalog offer view applies the live price, publication and variant activity rules.

## Shop and catalog

Use **Product Management** to create a category and product and then publish them. A product appears publicly when it is published and its category is active. Search matches name, description, category, SKU and active variant names and SKUs. The storefront offers category filtering, name or price sorting, recently updated sorting and pagination.

Edit an existing product to manage its variants. Give each variant a name, SKU and its own stock count. Leave fields blank to inherit price, fulfillment, material, colour, dimensions, weight and image as applicable. An override price replaces the product sale price for that variant. A variant can be deactivated independently, which removes it from public selection and blocks checkout for existing cart entries.

Customers can sign in to set the quantity of a standard product or a specific variant. The cart rechecks live prices, publication and availability. Available cart totals exclude rows that can no longer be purchased.

## Collection checkout

Collection checkout starts disabled. In **Collection orders**, authorized staff can enable cash on collection, record a collection location and instructions, select a collection-location tax rule and set the unpaid stock hold in hours. Enter the tax setting appropriate for the collection location and your registrations. The application rounds the tax to the nearest cent over the order subtotal. Cash on collection is available by default when collection checkout is enabled. Eligible isolated test orders can use the configured Stripe sandbox. Canadian catalog delivery uses the separate delivery policy and the same order records.

A customer reviews the location, tax and total and explicitly places an order. The application rechecks the reviewed cart and collection policy, then locks and reserves finished stock while creating the order. Made-to-order lines leave finished stock untouched. Quantities, catalog origin, effective SKU, material, colour, dimensions, unit prices and the collection policy are snapshotted. A checkout key makes a successful submission safe to retry.

An order starts awaiting payment. Staff with payment-confirmation rights record cash after receiving it. Staff can then mark the order collected. A customer or authorized staff can cancel an unpaid order. The expiration worker processes overdue unpaid orders, also releasing the stock once. Customers can see their own collection orders and status through the Shop.

## Customization requests

In **Product Management**, edit the product and enable **Accept customization requests**. Set the allowed percentage range, whether separate dimensions may be requested, the baseline print duration, the per-item surcharge and the quantity limit. A selected variant supplies the baseline dimensions, weight, material, colour and sale or standard price. Rules apply per product.

The estimate uses the ratio of requested bounding-box volume to baseline bounding-box volume. It scales the baseline weight and print minutes and applies the ratio to the baseline unit price before adding the surcharge. Each scaled value rounds up to its next whole unit. Variable geometry, infill and support material can make the actual result differ. Requested target weight and personalization instructions go into the review record.

A customer can submit the proposed specifications and see the request in the Shop. **Collection orders → Customization requests** shows the staff queue. An authorized reviewer can issue a CAD quote and a note, or decline with a reason. The request retains the submitted specification and estimate when product details or rules change. Staff set the quote validity when sending the offer. Eligible customers can review and accept it for collection. The server creates one made-to-order batch per quote, carries its specifications and exact quoted subtotal into the order, and consumes no AI allowance. Older quotations without a validity date require staff renewal before ordering. Collection checkout and sandbox Stripe payment use the existing order workflow.

## Public 3D previews

Edit a product in **Product Management** and upload a self-contained glTF 2.0 GLB under **Public model preview**. The limit is 12 MiB. Export an uncompressed preview with embedded resources. Staff choose a file intended for public distribution. The API serves the bytes only while the product is published in an active category.

Customers can load the Three.js preview on a product page. The viewer starts on demand and scales the displayed model from base product dimensions when a variant or customization estimate is selected. The preview is for visual inspection. It does not store changes to the model or generate manufacturing files.

## Access control

| Permission | Operations |
| --- | --- |
| `catalog.manage` | Change product data, variants, public model previews and customization rules |
| `commerce.configure` | Change the collection checkout policy |
| `orders.manage` | View and process collection orders |
| `payments.confirm`, with `orders.manage` | Confirm cash received |
| `customization.review` | View and review the customization queue |

New permissions are assigned to Super Admin by migration. Existing role management controls additional assignments. Customer endpoints enforce account ownership. Mutating browser requests check the configured `APP_URL` origin.

## Local verification

Set `DATABASE_URL` to an isolated PostgreSQL instance. The cart migration uses `UNIQUE NULLS NOT DISTINCT`, which requires PostgreSQL 15 or newer. Set `APP_URL` to the server origin. `BIND_ADDR` defaults to `127.0.0.1:3000`. Use `COOKIE_SECURE=false` only for an isolated HTTP development server.

Run `cargo fmt --check`, `cargo clippy --locked --all-targets`, and `cargo test --locked -- --include-ignored`. The ignored tests create disposable databases and apply the full migration chain. They cover catalog visibility, variant inheritance, cart ownership and repricing, concurrent checkout, checkout retries, order snapshots, stock release and customization calculations.

The local HTTP smoke used isolated fixtures for customer and staff sessions. It exercised catalog editing and variant creation, cart ownership and origin validation, disabled checkout, quoted amount checking, order placement and retry, staff payment confirmation and order privacy, then customization rule setup, estimation, submission and staff review.

## Remaining scope

See the [platform completion matrix](platform-completion-matrix.md) for active gaps, the [Canadian delivery guide](canadian-delivery.md) for rates and tax rules, and the [payment operator guide](checkout-payments.md) for Stripe sandbox and refund configuration. Collection checkout and catalog customization can be enabled independently.

## Catalog retail policies

Staff with catalog.pricing.manage can edit a product and load cost-based pricing for it or a variant. Use CAD cents for base cost, overhead, packaging, fixed fees, minimum price and optional override. Enter markup or target margin and processing fees in basis points. A save requires a reason and the current revision. The audit log records the inputs and result. Only staff with this permission can read the policy.

The policy takes precedence over fixed sale prices. A variant with its own policy uses its own price and floor. Otherwise it inherits the product floor and membership setting, with any fixed variant price raised to that floor. Membership and promotion discounts cannot reduce a line below its minimum. The customization estimate uses the current offer. A staff quote freezes the applicable floor times quantity at review. Existing quotes and orders keep their original terms.

## Digital catalog

Staff with commerce.digital.publish can publish an approved version with an enabled digital policy, a licensed GLB and license terms. Confirm distribution rights and provide a public title and description. The catalog at /shop/digital/ supports search and license filters. It uses a separate public listing ID. Replacing the deliverable, disabling the policy or withdrawing approval removes the listing. Recheck rights before publishing again.

Buyers review the license, billing address, taxes and any promotions through the existing Studio digital checkout. A paid entitlement retains its original file, license, expiration and download limit after withdrawal. Access remains scoped to the purchaser.

A combined collection order can include saved eligible digital licenses and physical cart items or quotations. Customers select a billing address for the licenses. Collection tax applies to the physical items and the configured destination rule for the billing province applies to the licenses. The order has no freight charge. Verified payment activates digital entitlements independently of collection.

## Finished-stock exceptions

Migration 0097 adds an append-only exception ledger. In Product Management, select a product to record a base-product or variant movement. With `inventory.adjust`, record a signed stock adjustment, remove damaged available units with a negative quantity, or inspect a return against its fulfilled order-line ID. Resalable returns increase available stock. Damaged returns consume return eligibility without adding available units. The original fulfilled quantity limits total returns across all inspections.

Keep settlement and merchandise inspection separate. A refund never adds items to available stock. Record a returned unit only after inspection. Exception history includes the actor, reason, timestamp, and before and after counts. Existing checkout still controls reservation and cancellation release.

The product stock report shows available units, awaiting-payment reservations, paid or fulfilled units, and recorded returns and damage. Sold quantities are gross historical units. Set a per-product or per-variant low-stock threshold to show a warning when available stock reaches or falls below it. This warning appears in the stock report. Leave the field blank to clear it.
