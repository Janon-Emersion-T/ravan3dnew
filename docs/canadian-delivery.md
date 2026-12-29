# Canadian delivery

Standard catalog products and variants use the shared cart, stock reservation, CAD order and refund records. Migration 0017 adds private Canadian addresses, delivery service zones, destination taxes, shipment tracking, and shipping totals on orders and payment snapshots. Pickup keeps its existing policy.

## Configure a delivery service

1. Open **Collection orders → Canadian delivery and destination taxes**. The section requires `commerce.configure`.
2. Configure at least one delivery zone. Use a province or territory and optionally a three-character postal prefix. An exact prefix takes precedence over the province-wide rule. An inactive exact prefix excludes that area.
3. Enter the carrier name, base parcel cost, billable-weight price per kilogram, approved outer parcel dimensions, packaging weight, padding and loaded weight limit. Enter the carrier's dimensional divisor in cm³/kg where applicable. A zero divisor uses gross weight.
4. Add a reviewed tax configuration for each destination. Rates use basis points. Configure whether each tax applies to freight. A saved all-zero rule is an explicit merchant decision. A missing rule prevents a delivery order. The application supplies no default rates or registrations.
5. Set bank transfer instructions and an unpaid stock hold. Enable delivery when the zones, packaging and tax rules are ready. Staff confirm bank transfer only after receiving it. Eligible test orders can instead use the existing Stripe sandbox checkout when it is enabled.

## Calculations and private data

The packer uses one configured parcel per product unit, with no assumptions about consolidation or rotated irregular shapes beyond comparing rectangular dimensions. It checks product dimensions against the interior dimensions and weight against the loaded limit. The billable weight is the greater of gross and dimensional weight. The amount-based free shipping threshold applies after packaging eligibility is checked. Staff must handle products outside these constraints through a separate quote.

Customers manage up to 20 Canadian addresses from their account. Postal codes are normalized and checked for format and provincial compatibility. The check does not establish that the street address is deliverable. At checkout, customers select a shipping address and optionally a different billing address. Both are frozen on the order. Price, tax, packaging or address changes between review and confirmation invalidate the reviewed checkout. Customer and staff order endpoints apply the existing session and permission rules.

Each configured tax component is calculated on the merchandise subtotal and, when selected for that component, the shipping charge. Amounts are rounded to cents per component. The order retains the bases and calculated amounts. This checkout uses configured rules for standard physical catalog products. Staff can record registration references and effective dates by destination and component. An inactive or expired recorded registration blocks checkout when that tax would be charged. Existing tax rules continue to apply while no registration record exists for a component. Staff can record a customer exemption with an evidence reference and a bounded validity period. The shipping quote applies the exemption only to the specified customer, destination and component, and the confirmed order freezes its tax totals and exemption IDs. Product tax classifications and separate collection and digital tax controls remain open. On isolated Stripe test data, administrators can require an additional Stripe Tax comparison and configure the product and freight tax codes. A mismatch or unavailable Stripe result prevents order placement. A successful comparison is bound to the customer and the reviewed quote for up to 15 minutes and saved on the confirmed order. After confirmed payment, the Stripe Tax ledger posts the saved calculation. Successful refunds queue a full reversal, an order-wide flat partial reversal, or an exact component reversal when the original receipt supports one. The application stores the actual Stripe allocation in an immutable receipt. The worker uses the Stripe mode bound to its database. Use **Stripe Tax ledger** in the order details to inspect pending jobs or reconcile a verified transaction ID when automatic retries stop. Reconciliation preserves the original order and refund totals. Reversal receipts are checked against the remaining merchandise and tax balances under the same order lock. Saving a staff-reconciled receipt and its audit record uses one transaction. Production registration approval and external sandbox contract verification remain open.

## Shipment and refunds

In the order detail, staff with `orders.manage` record dispatch and a tracking reference after payment is confirmed. An optional HTTPS link points to the carrier. Staff can correct tracking details before marking the shipment delivered. Delivery updates the existing order fulfillment state. Customers see the status and tracking on their own order. The order uses one shipment record for the set of parcels.

Existing cancellation and expiry rules release unpaid stock reservations. The refund workflow can record a bank transfer refund after the operator has returned the payment. Paid refunds do not automatically restore inventory.

## Verification

The PostgreSQL delivery test covers fresh migration, owner-scoped addresses, missing destination rules, gross and dimensional weights, tax rounding, concurrent checkout retries, immutable snapshots and stock. The HTTP smoke suite covers authorized zone and tax configuration, address management, delivery purchase, bank transfer confirmation and shipment tracking. The browser smoke checks the address book at a mobile viewport.

References

- [Canada Post postal codes](https://www.canadapost-postescanada.ca/cpc/en/support/articles/addressing-guidelines/postal-codes.page)
- [CRA GST/HST and place-of-supply rules](https://www.canada.ca/en/revenue-agency/services/tax/businesses/topics/gst-hst-businesses/charge-collect-place-supply.html)
- [Stripe Tax Calculations](https://docs.stripe.com/api/tax/calculations/create)
- [Stripe Tax transaction posting](https://docs.stripe.com/api/tax/transactions/create_from_calculation)
- [Stripe Tax reversals](https://docs.stripe.com/api/tax/transactions/create_reversal)

## Catalog promotions

Staff with the Promotions permission can set up a code in Commerce → Promotions. Percentage rules use basis points and fixed discounts use CAD cents. Bonus-credit rules specify a number of Studio credits. A free-delivery rule uses zero as its amount and applies to the entire quoted delivery when the cart includes an eligible product. Customer, tier and product restrictions can be combined. Carts accept up to five compatible codes separated by commas. A rule can explicitly allow stacking with membership discounts.

Reviewing checkout shows eligible savings. Placing the order reserves the redemption alongside finished-product stock, using the current limits, expiration and reviewed quote. Cancellation and expiry release the reservation. A confirmed payment consumes the redemption and issues any bonus credits once, with a 30-day expiry. A successful full refund revokes the order’s bonus grant. Fixed discounts are allocated deterministically over eligible catalog lines and the order stores exact charged cents. Service quotes and digital purchases still need promotion integration.
