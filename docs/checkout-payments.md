# Collection payments and refunds

Collection orders use the existing catalog cart, Studio quotation, stock reservation and fulfillment records. Canadian shipping, approved catalog customization quotes and Studio credit packages also use these payment adapters and records. A customer can select Stripe from an unpaid eligible order. PostgreSQL stores a payable with the order owner, immutable checkout identity, CAD amount, tax snapshot and provider references. The cash confirmation and order cancellation handlers reject Stripe orders. The expiry worker releases stock after provider-confirmed Checkout expiry. Customer cancellation explicitly expires the provider session first.

Customers can review Canadian delivery from a current staff-approved catalog customization request or an accepted Studio manufacturing quote. Checkout uses the customer's saved addresses, the applicable postal-prefix rate, the approved item dimensions and weight, and destination tax rules. Eligible service promotions are revalidated on confirmation. The order retains the approved specification and the delivery and tax snapshots. Collection and delivery share the same single-purchase restriction. Studio manufacturing uses the existing paid-order fulfillment gates and partner shipment tracking.

Order details expose a stable `id` for each purchased line. Quoted lines also expose a `quote_purchase_id`. When exact-cent pricing splits a customized quantity into two unit prices, both lines share that purchase ID. Manufacturing uses the quote assigned to the specific order line when locating the approved partner terms. Migration 0076 links historical quoted lines to their existing orders and excludes professional design stage payments from these manufacturing and customization links.

When reviewing delivery for an approved quotation, customers with physical items in their cart can include those items in the same order. Checkout reviews all parcels and destination tax together, reserves finished stock in the order transaction and preserves the separate quote purchase. The combined checkout supports the cart promotion stack or the quotation promotion stack. Remove the saved cart codes before entering quotation codes. Cancelling an unpaid combined order releases reserved finished stock.

Customers can save approved customization and manufacturing quotes and eligible digital licenses from their purchase reviews. In the cart, select the saved offers to include and choose **Review combined checkout**. Physical cart items are optional. An eligible physical order can include several quotation purchases for collection or delivery. A delivery order can also include eligible digital licenses. Digital-only orders use the existing digital checkout. Mixed delivery with digital licenses is available under local Canadian tax rules. Shops requiring Stripe Tax comparison need separate provider tax validation for these orders.

Review returns the supported payment choices for the selected fulfillment method. Confirmation rechecks method restrictions before committing the order and binds the selected method to the retry key. A selected Stripe order can be cancelled or expired locally until a provider attempt is recorded. Checkout revalidates the selected offers, reserves stock and promotions, and removes purchased offers in the order transaction. The catalog promotion stack applies to eligible catalog items and freight. To apply service-specific codes, remove the catalog codes and select one saved quotation or license as the promotion target. Existing scope, price floor, stacking and redemption rules apply. Eligible membership pricing applies before confirmation. Migration 0078 records physical and digital tax evidence on each purchased line and a separate shipping tax total on the order. Each digital license activates through existing payment confirmation and carries its own download terms.

## Activate on isolated test data

1. Set up a Stripe sandbox and a dedicated application database with test orders only.
2. Supply `RAVAN_STRIPE_MODE=test`, `RAVAN_STRIPE_ISOLATED_TEST_DATA=true`, `RAVAN_STRIPE_TEST_KEY` and `RAVAN_STRIPE_TEST_WEBHOOK_SECRET` through the deployment secret store. Supply the externally reachable application origin through `APP_URL`. The adapter accepts test-mode Stripe keys and verifies test-mode responses.
3. Configure a Stripe event endpoint at `/api/payments/stripe/webhook` for `checkout.session.completed`, `checkout.session.expired`, `checkout.session.async_payment_succeeded`, `refund.created`, `refund.updated` and `refund.failed`. Use its signing secret. When using the Stripe CLI locally, use the secret for that listener.
4. Open **Collection orders** as a user with `payments.configure`. Test the connection and enable Stripe test checkout. The provider can be disabled without getting in the way of reviewing existing orders.
5. Create a collection order with at least one hour remaining on its hold and a payable amount from CAD 0.50 to CAD 999,999.99. Open Stripe test checkout from the order page. The payment updates the order only after server validation of the session, payable, customer, price version, amount, currency and provider payment identity.

## Configure production Stripe

1. Use a dedicated production application database and an HTTPS application origin. Set `RAVAN_STRIPE_MODE=live`, `RAVAN_STRIPE_LIVE_KEY` (a restricted `rk_live_` or secret `sk_live_` API key), and `RAVAN_STRIPE_LIVE_WEBHOOK_SECRET` in the server secret store. Remove all test credential variables, the legacy `RAVAN_STRIPE_WEBHOOK_SECRET`, and `RAVAN_STRIPE_ISOLATED_TEST_DATA` from this deployment.
2. Configure the live Stripe webhook endpoint for the same payment, membership, refund and dispute event families as the isolated sandbox. Use the live endpoint's signing secret. The adapter checks signed event mode, Checkout Session ID mode and provider object mode where applicable.
3. Startup binds the database to its first configured mode. Migration 0101 binds databases containing legacy Stripe activity or configured subscription prices to test. Maintain separate databases and backups for the two modes, including separate membership price IDs. A restored database retains its original mode.
4. After authorized activation, use the staff connection check before enabling payments. This checks the Stripe balance response mode. Verify the provider account and permissions in the Stripe Dashboard and use the isolated sandbox for transaction acceptance.

The administrator interface reports the selected mode and availability without returning credentials.

## Recover an ambiguous operation

A payment request is saved before it is sent and uses a stable Stripe idempotency key. A failed browser return can be handled by reopening the order. If a session was created but the application lost the response, staff with `payments.reconcile` can enter the verified Checkout Session ID in the order's payment panel. The application retrieves that session from Stripe and verifies the stored snapshot before applying a state transition. Keep the stock reserved while the provider outcome is unknown. An order with no usable session reference uses manual reconciliation.

## Issue a refund

Staff with `payments.refund` can initiate a full or partial refund by amount. For cash, confirm in the interface that the money was already returned. For Stripe, the refund uses the configured account and mode against the recorded PaymentIntent. A pending refund reserves the amount against additional refunds. Exact retries use the same refund key. After the retry window, use the recorded or verified Stripe refund ID in **Reconcile refund**. Customers see refund amounts and statuses on their order. Automatic inventory adjustments are limited to unpaid order cancellation and expiry. Track returned stock through the inventory workflow before adjusting availability.

Staff may allocate refunds to eligible physical line quantities or the freight charge using saved checkout tax evidence. Stripe Tax scoped reversals require a posted original receipt with a matching component. Legacy merchandise receipts without a provider line identifier still support the order-wide workflow. The worker checks exact net and tax amounts and the original component before recording a scoped reversal.

Signed subscription dispute events bind to verified invoice payment allocations. An open or lost dispute holds that invoice's benefits and recurring credit grants and blocks new refunds against that payment. A won or closed warning releases the corresponding hold. The billing history shows recorded disputes to staff with reconciliation permission.

## Verify locally

Run the ignored PostgreSQL test suite on an isolated database. It covers a loopback Checkout mock, signature and timestamp verification, payment identity checks, duplicate delivery, state ordering, stock release and amount-limited refund accounting. The HTTP smoke suite can exercise signed fixtures when the test server and smoke script receive the same disposable `RAVAN_STRIPE_WEBHOOK_SECRET`. Omit the Stripe API key from this fixture.

Provider references

- [Stripe Checkout Sessions](https://docs.stripe.com/api/checkout/sessions/create)
- [Stripe webhook endpoint management](https://docs.stripe.com/events/manage-webhook-endpoints)
- [Stripe order fulfillment](https://docs.stripe.com/checkout/fulfillment)
- [Stripe idempotency](https://docs.stripe.com/api/idempotent_requests)
- [Stripe refunds](https://docs.stripe.com/api/refunds/create)


## Subscription invoice history and refunds

In Commerce → Memberships, enter the customer UUID under **Subscription billing history**. Staff with `payments.reconcile` can view paid invoices for current and ended subscriptions and refresh their payment allocations and refunds. To issue a sandbox refund, staff also need `payments.refund` and must enter their current staff password. Select the payment allocation, check its available CAD cents, enter the amount and record a reason. For an invoice paid with multiple eligible payment intents, refund the appropriate amount on each allocation.

The Stripe test key needs invoice-payment and payment-intent read access, plus refund read and write access. The same signed Stripe webhook endpoint processes `invoice.paid`, `refund.created`, `refund.updated` and `refund.failed`. Paid invoices automatically bind verified allocations and import any refunds already present in Stripe. Use **Reconcile Stripe refunds** to recover earlier invoices or missed events.

An eligible payment intent must be captured in CAD for the customer and its full captured amount must be allocated to this invoice. A split invoice can use multiple such intents. Invoices with an out-of-band or unsupported payment, or a single intent shared between multiple invoices, require separate staff review. [Stripe invoice payments](https://docs.stripe.com/api/invoice-payment/list) and [Stripe refunds](https://docs.stripe.com/api/refunds/create)

A successful partial refund reduces lifetime qualifying spend and preserves that invoice’s service period. Fully refunding all of the invoice’s paid cents ends eligibility for its service period and revokes unused recurring credits funded by that invoice. Used credits remain recorded. An active subscription can still renew. Zero-dollar plan-change invoices retain their existing activation rules.

Ravan3D reserves a refund request before contacting Stripe. If the response is uncertain, use **Resume refund** to reuse its key or reconcile it against Stripe. After 23 hours, a request without a Stripe refund reference requires reconciliation before any further action. Failed or canceled requests with verified Stripe status release the local reservation. Staff can review changes in the audit log. The loopback fixtures cover creation, allocation and reconciliation. Stripe sandbox credentials and delivered webhooks are still required for external verification.

## Credit and digital purchase promotions

Select eligible purchases when configuring a promotion in Commerce. Generation credit packages and private digital model licenses can use fixed discounts, percentage discounts or bonus credits. Existing rules default to catalog eligibility. Product-restricted and free-delivery rules apply to the catalog.

The customer enters the code before reviewing the purchase. The promotion reduces the taxable service amount and is verified again when the order is created. A zero-total service order activates the purchased entitlement without collecting a payment. A bonus credit grant uses the existing verified-payment ledger.

Cancellation or expiry releases pending reservations. Staff may configure a code to restore its redemption after a full refund. A redemption remains counted when its bonus credits were used or reserved. Full refunds revoke any unused balance of a bonus grant. Partial refunds leave eligibility and bonus credit behavior unchanged.


## Promotions on accepted service quotes

Eligible promotions can be applied when reviewing a customized catalog collection quote or a professional design full payment or balance. The accepted source quotation retains its original price. The order records the accepted payable amount and the applied promotion independently.

Professional design deposits use the original quoted amount. When a customer applies a promotion to the final balance, the tax calculation uses the discounted total and deducts the tax already collected on the deposit.

## Promotions on partner-priced Studio manufacturing

In Commerce → Promotions, select **Partner-priced Studio manufacturing** on a fixed or percentage discount or bonus credit rule. A customer can enter the code when reviewing collection payment for an accepted, partner-priced manufacturing quotation. The order captures the applied promotion independently of the accepted quotation and supplier costs.

A discount stops at the cost recovery floor captured by the accepted quotation, including the originally configured fees and minimum selling price. If the quote already includes a membership discount, enable **Stack with membership discounts** on an eligible rule. The discounted subtotal determines collection tax. Redemptions and bonus credit use the shared order promotion ledger.

## Membership purchase promotions

Choose **Membership first invoice** in Commerce → Promotions. Customers can review up to five compatible codes on a new subscription before opening Stripe Checkout. The review shows the first-invoice discount and any eligible bonus credits. The recurring price remains visible during review.

Use an exclusive-tax CAD recurring price for promoted plans. Stripe Checkout collects the address and calculates tax. Ravan3D combines the approved discounts into one single-use sandbox coupon for the first invoice. Bonus credits are granted after the first paid invoice is verified. A partial refund preserves those credits. A full refund revokes the invoice's promotion credits and restores eligible code use under the rule's refund policy.

The isolated Stripe test key needs coupon write access in addition to the existing price, invoice and Checkout permissions. Loopback tests cover coupon creation, invoice validation, duplicate events and refund restoration. External sandbox checkout and actual webhook delivery require configured Stripe test credentials. [Stripe Checkout discounts](https://docs.stripe.com/payments/checkout/discounts.md?ui=full-page)

## Combining promotion codes

Customers can enter up to five comma-separated codes in a supported order checkout. Every selected code must allow combinations, and each exclusive stacking group can contribute one code. The highest-priority code applies first. When priorities match, codes apply in alphabetical order. Percentage and fixed discounts run against the remaining eligible subtotal. An individual price floor still applies, and an order can use one free-delivery code.

Each code retains its own eligibility, spending and membership rules, redemption limits and refund behavior. The order reserves the selected codes together and records separate redemptions. Bonus credits are issued once per code after payment. Refunds reconcile each code and its credit grant independently. Existing codes require staff to enable combinations before customers can stack them.

## Commerce notifications

Payment confirmation, fulfillment, refunds and production events create account notifications. Portal assignments and staff messages create scoped partner notices. The same event key is used on retries so users receive one notice per event. Unread state is stored per recipient.

Staff with `notifications.manage` can edit template subjects and bodies, and enable website and email delivery under Commerce > Notifications. Production templates can use `{status}`. Customers and printing partners opt into the relevant email category from Account > Notifications. Commerce email is disabled by default at both levels.

Email uses the existing SMTP worker. Configure `SMTP_HOST`, `SMTP_PORT`, `SMTP_USERNAME`, `SMTP_PASSWORD` and `SMTP_FROM_EMAIL` for an authorized relay. The Commerce delivery summary shows pending, sent and exhausted entries. Delivery retries use the existing exponential backoff and stop after eight attempts. Browser push and VAPID configuration remain open.

## Customer order PDFs

Customers can download invoices and receipts for paid orders from the order detail. Successful refunds expose a refund confirmation and credit note. The first issuance saves an immutable snapshot and PDF. Later downloads retrieve the saved file and retain its number, financial amounts and business information.

Staff with `documents.configure` can update the business name, address, registration details, heading colour and number prefixes under Commerce > Financial documents. Supply the actual business and tax registration numbers where applicable. Each document type has its own sequence, and changing a prefix does not reset the sequence. Migration 0045 adds the settings, sequences and immutable document store.

The embedded font covers Latin, Greek and Cyrillic text. Other scripts require additional fonts and layout support. [Noto Sans source and licence](https://github.com/google/fonts/tree/d50d12f162efc7bde4ce60f64b03949c56c9f317/ofl/notosans)

Studio customers can also download their professional design and manufacturing quotations. The PDF records the quote subtotal, expiry and applicable deposit before tax. Checkout calculates the applicable tax. Quotation documents use a separate configurable prefix and sequence. Manufacturing quotations contain the customer price and quantity. Private partner quotes and cost details stay in the manufacturing workspace.

Membership billing history includes confirmed subscription invoices after cancellation. When the existing Stripe test integration is configured, customers can open Stripe's finalized invoice PDF from each entry. Ravan3D verifies the invoice, customer, subscription, paid amount and CAD currency against the billing journal before returning the Stripe PDF link. Stripe provides the branding, invoice number, line items and tax values for these invoices. The restricted test key needs invoice read access. [Stripe invoice API](https://docs.stripe.com/api/invoices/object)

## Financial activity report

Commerce > Financial activity requires `commerce.finance.report`. Filter by inclusive UTC dates, activity, customer ID or partner ID. The summary groups totals by activity, service and currency. The activity table shows the reference and date basis for each entry. CSV contains the filtered entries with amounts in millionths of the stated currency. An empty amount means the amount is unknown. Exports allow up to 10,000 rows per date and entity selection.

Current payment aging uses the same permission and offers customer and partner filters, pagination and CSV. Customer balances are positive awaiting-payment orders aged from payment hold expiry. Partner balances include positive approved and disputed invoices after settlements, credit notes and applied credits. Partner due dates use the invoice submission date plus the assignment's payment terms, with the current partner terms shown as the fallback for older assignments. The aging report is a current snapshot and its CSV amounts are in CAD cents. Set three ascending period boundaries in days, defaulting to 30, 60 and 90. Account totals show outstanding, overdue and disputed amounts. Expand a reference to see original amounts, partial payments, credit notes, applied credits or customer payment events. Customer orders leave aging on full payment or expiry. The existing customer payable records support full settlement only.

Orders use the first recorded payment confirmation. Subscription sales use the stored billing-period start, and refunds use their recorded confirmation or provider refund date. A sale includes the amount paid, with order tax and shipping charged shown separately where recorded. Promotion discounts are an informational breakdown of prices already charged. Refund totals use the returned amount. The report has no tax split for amount-only refunds or legacy subscription invoice totals.

Manufacturing activity records approval movements and partner credit notes. Cash settlement and transfers between invoices are ledger movements, so the activity report counts the invoice expense once. Provider costs use the explicit amount and currency returned by the provider. Missing cost or currency remains unknown, including unsuccessful and abandoned requests with no reported charge. Currencies stay separate. Payment processing fees, actual packaging and shipping costs, and contribution reporting require additional cost records.

Staff with `commerce.finance.cost.manage` can open **Order expenses** on the Financial Activity page, enter an order ID and record documented packaging, shipping, payment processing, design and other costs in CAD cents. Use a unique document line or allocated source reference for each actual cost. Supplier invoices and provider costs already flow into the report, so record only expenses outside those ledgers. Missing category amounts display as unknown.

To correct a posted expense, record a reversal with its effective date and reason. Then record the corrected cost under a new source reference. The original entry and its reversal remain in the dated activity and CSV. Reversal retries return the original result, and the ledger accepts at most one reversal per expense. Recording or reversing expenses has no effect on customer prices or payments.

The order contribution panel shows revenue excluding tax and the original estimated contribution for an eligible Studio manufacturing quote. An expense can apply to one line or the whole order. Whole-order expenses use line prices as weights, or equal weights when every line has zero price. Remaining cents go to the largest fractional shares with ties broken by line ID. Reversals cancel the original line amounts exactly.

Review each category as unknown, confirmed zero, not applicable, or complete with recorded costs. A complete review loses effect when the underlying cost evidence changes. Actual contribution and margin require settled revenue and a current review for every category. Contribution uses posted Stripe Tax reversal amounts, exact zero tax, or a full refund that leaves no retained revenue. A partial refund with no verified tax split leaves contribution incomplete. Unallocated Studio provider usage also remains incomplete. Provider costs in Financial Activity retain their original currencies. The original quote estimate shows the price and policy used at quotation time.

### Shared project expenses

Open **Shared project expenses** in Financial Activity and enter a Studio project ID. Select a settled provider usage record, including a released charge, or enter a professional design invoice against its request. Choose paid project lines to split the converted amount by price. Leave all unchecked to classify the charge as unallocated. A provider charge without an amount or currency remains unresolved. For foreign costs supply the documented CAD rate per source unit, source and effective date. The system rounds once to the nearest cent with halves rounded up before allocating the remainder.

Use the latest snapshot to correct a rate or allocation. Enter the reason and reselect the intended lines. Earlier snapshots remain available for audit. Affected orders require a fresh review. Financial Activity counts provider costs once in the original currency. Design references are unique across project and order expenses.

### Profitability

Select a payment confirmation date range of up to 366 days, a grouping and optional customer or group ID. Service keys include catalog, customized, studio_manufacturing, design, digital and credits. Product and variant reports include lines with the corresponding ID. The CSV covers the entire filtered result up to 10,000 groups.

Net revenue uses the actual paid total less tax and successful refunds, including verified refund tax. The report counts the whole order once when all lines belong to the same group. For mixed groups it only uses line prices when they reconcile to the net order amount without shipping or adjustments. A missing review or unreconciled allocation leaves actual contribution blank. The supplier comparison uses the approved quote including shipping and the approved invoices less credit notes. Settlement payments and credit transfers do not change costs.

The unallocated panel covers the period and customer filter independently of the selected group. A missing conversion leaves its currency total unresolved. Estimates use original Studio manufacturing terms. The variance is actual less estimated.

### Service pricing

Staff with commerce.pricing.manage and the relevant service permission can expand Cost-based pricing on professional quotes, digital licenses, credit packages and membership tiers. Enter CAD cents, rates in basis points and a reason. Selecting calculated pricing replaces the fixed price with the calculated amount or a permitted override. Saving with calculated pricing disabled uses the fixed amount and clears the service floor. The audit log records the calculation inputs.

Digital and credit prices may include a membership discount. Design quotes freeze the final price and floor at issue. A deposit counts toward that floor when discounting the balance. Membership tiers require the configured subscription price to match the calculation and do not apply membership discounts to themselves. Verify the Stripe price separately before offering a tier.

### Verified manual receipts

Staff with order management and payment-confirmation permissions can record a cash collection or bank transfer receipt using the verified amount in CAD cents and a unique reference per method. The order stays awaiting payment until verified receipts cover its total. While a partial balance exists, the order retains its stock reservation, and cancellation and switching to Stripe are blocked. Staff can reverse an unresolved receipt with a reason. The reversal preserves the original receipt. Fully settled orders use the refund workflow. Customers see verified amounts and the balance on their own order.

### Eligibility and customer evidence

In Commerce, staff with payment-configuration permission can add or remove a payment method restriction. The selected filters all have to match for the rule to apply. A rule with no filters applies to every paid order using that method. New checkouts use the existing default method and reject the transaction if it is restricted. Stripe availability is also checked before switching an order online. Existing manual settlements remain available for orders already placed. Rules are audited.

Customers can submit a bank transfer reference and an optional JPEG or PNG photograph from an awaiting bank transfer order. The photograph is limited to 2 MB, normalized on the server, and available only to the order owner and authorized payment-confirmation staff. Submission has no effect on the verified balance. Staff record a receipt separately after verifying actual funds.

### Refund requests, allocations, and disputes

An order owner can request a refund against the outstanding refundable amount. Staff with refund permission can approve an exact amount or decline with a customer-visible decision note. Approval alone does not create a refund. Use the approved request's action to record a confirmed manual return or issue the existing Stripe test refund. Each approved request links to at most one refund.

Order refunds can allocate to a physical line quantity or the entire original shipping charge when the order has exact local checkout tax evidence or zero tax. For repeated line refunds the tax allocation uses the cumulative units refunded so the final unit receives any remaining cent. Orders with prior unallocated refunds or Stripe Tax reversal jobs cannot use allocation until the applicable tax and previous refund evidence can be attributed. Settlement for a physical or shipping adjustment preserves unrelated digital entitlements.

Signed Stripe order-dispute events record the status, disputed CAD amount, reason, and evidence deadline. Open or lost disputes hold fulfillment and digital downloads, and block new refunds. A won dispute or closed inquiry removes the dispute hold. The Commerce Stripe view displays the current status for reconciliation staff. Submit evidence through the Stripe Dashboard. Subscription invoice disputes and external test-account verification remain open. [Stripe dispute object](https://docs.stripe.com/api/disputes/object) · [Stripe event types](https://docs.stripe.com/api/events/types)

Set an owner-approved photograph retention period in Commerce. Cleanup is disabled by default. The period begins after the later of submission or the order's last recorded update, and applies only to fulfilled, cancelled, or expired orders. Unresolved refund requests, in-flight refunds, and unresolved or lost disputes keep evidence available. Eligible photographs stop appearing in download responses and are removed by the background worker. The original reference and removal timestamp remain available for audit. Configure backup retention separately.
