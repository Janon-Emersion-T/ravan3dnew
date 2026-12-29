# Printing partners

Ravan3D coordinates orders and its external printing partners carry out production. The directory in Commerce → Printing partners is restricted to staff with `manufacturing.partners.manage` through existing staff authentication and MFA.

1. Add a company with its primary contact, priority, payment terms and quality standards. Set availability when it can accept new work.
2. Add each operating location and set the Canadian provinces or territories it serves. Configure shipment to Ravan3D, direct shipment or collection per location.
3. Add each capability at the corresponding location. Record printing technology, material, color, surface finish, build dimensions, CAD setup, unit and shipping costs, minimum quantity, turnaround and restrictions.
4. Record performance observations for quality, punctuality, reliability and rework. Staff can review the 50 most recent observations for a partner.

Availability can be switched off at the company, location or capability level. Partner costs and contacts are visible to authorized staff.

## Manual production work

Staff with `manufacturing.assign` can open a paid order in Commerce and follow **Manufacturing assignments**. For each line requiring work, select a capability, destination and allocation quantity. Assign remaining units to another partner as needed. Review the line's allocated, manufactured, shipped and delivered totals before issuing more work. Each assignment keeps its own partner cost, progress, inspections, shipments and invoice records. The customer order retains its agreed price.

For a Studio line priced from a partner quotation, issue the original full-quantity assignment against the quoted capability, or obtain a separate approved quote for each allocation. Use the same Studio request and reviewed model version and keep the accepted manufacturing specification and destination. Set the quote quantity to the number of units in the allocation. Select that approved quote on the assignment form. The new procurement costs stay private.

A rejection or cancellation before printing releases the allocation's units. After printing begins, units remain committed until staff with `manufacturing.reassign` confirm that the partner produced and shipped no usable units. Record the reason with the confirmation. An inspection pass, production readiness record or any shipment requires separate resolution before those units can be replaced.

## Partner portal

Under Printing partners, staff with `manufacturing.portal.manage` grant portal access to an existing verified account by email. Each account belongs to one printing partner. Disable its portal access to revoke visibility and downloads.

Staff can choose the portal channel when assigning a paid order line. The partner signs in at `/manufacturing/partner/` to accept or reject its own assignment. Staff may explicitly share a reviewed Studio GLB, when available. The download opens after partner acceptance and closes if the job is cancelled, the order is fully refunded, or the file loses approval. Retail prices, customer projects and unrelated partner records stay outside the portal.

External provider integrations require a documented provider contract. [Manufacturing adapter contract](manufacturing-adapters.md)

## Partner quotations

Open Partner quotations from the Studio manufacturing request. Specify dimensions, material, colors, finish, quantity and destination. The candidate search checks active capabilities, service regions, quantity minimums and portal availability. Choose one capability per vendor. Sharing the reviewed model is optional and only invited partners may access it while the request stays open.

Partners can ask private questions, decline, or submit and revise CAD quotations with unit, setup and shipping charges, weight, duration, completion date, expiration and restrictions. Staff see all responses, may reject a revision and can approve one current, unexpired response. Approval freezes the selected terms and closes the request to further revisions.

## Retail quotation pricing

Staff can preview and issue the customer quotation from the approved partner response. Configure the retail policy in Partner quotations to use either markup on cost or target profit margin, with pre-tax payment fee estimates, packaging, overhead and a minimum selling price. Quote staff enter any incremental AI, design, customization or other expenses they want to recover. Amounts are CAD cents. Membership discounts can lower the calculated price down to the cost-recovery or minimum-price floor, whichever is higher.

Revising the policy after a preview requires staff to review a changed total. Issued quotes preserve the customer amount and the approved quantity, model and validity window. The separate staff-only pricing record preserves the estimate and profit assumptions. For a partner-priced paid order, partner assignments use the selected capability, destination and approved quote costs even if the partner changes its advertised rates. Eligible collection promotions preserve the accepted customer quote and cost recovery floor. See [Studio manufacturing promotions](checkout-payments.md#promotions-on-partner-priced-studio-manufacturing).

## Partner selection

Manual mode lets staff choose an eligible current quote. Hybrid mode lets staff request a ranked comparison. Automatic mode records a new recommendation whenever a partner answers, revises or declines, or staff reject a quote. Staff with selection configuration access can set weights for manufacturing and setup cost, shipping, turnaround, quality, reliability and configured partner priority. Quotes that no longer match the request or have expired are excluded. Quality and reliability use observations from the last 180 days and start with a neutral score for new partners.

Staff still approve a quotation before issuing manufacturing work. In hybrid and automatic modes, anyone selecting a lower-ranked quote must hold override permission and enter a reason. The approval snapshot records the selected rank, recommended quote, policy revision and override reason. Automatic ranking does not issue a binding manufacturing order.


## Production progress

Staff with `manufacturing.workflow.manage` can configure preparation, post-processing and packaging as required stages on the Manufacturing assignments page. The initial settings preserve the existing production path through printing and quality inspection. Changes apply to the next transition. An assignment already in an optional stage can still leave that stage after the setting is disabled.

When partner progress is enabled, portal users can update schedules and advance their own accepted work through enabled stages. Ravan3D staff retain the quality decision, can request rework with a reason, and record completion. Staff see the assignment timeline and notes. Customers see the current stage and estimated completion date on their order. The estimate is a production forecast. Shipment dates and tracking use the separate delivery workflow.


## Quality inspections

Open Quality inspections on an assignment in the quality inspection stage. The partner can submit findings and an optional measured weight. Staff with `manufacturing.quality.inspect` can enter the Ravan3D decision for that inspection cycle.

Upload evidence to your inspection record before the assignment leaves quality inspection. Each inspection accepts four JPEG or PNG photographs, with a maximum of sixteen per assignment. Files are limited to 2 MB and 2560 pixels per side. The system stores a decoded JPEG without source metadata. Staff and the assigned partner can download the evidence through scoped attachment links.

Enable **Require a staff inspection result** in Production workflow settings to require a staff pass before packaging or readiness, or a staff rework finding before returning work. The setting is off initially. Each return to quality inspection starts a fresh cycle. The assigned partner's finding informs the staff decision.


## Split shipments

Staff with `manufacturing.shipments.manage` and the assigned portal partner can record packages from a ready assignment destined for the customer or Ravan3D. Enter the package quantity, carrier and tracking number. The sum of dispatched packages is capped at the assignment quantity. Recording the first package locks cancellation and manual completion. Confirm delivery of every unit to close the production obligation.

Staff confirm delivery per package. Each assignment reaches Delivered once every allocated unit has been received. The customer order is fulfilled when every required quantity reaches the customer. A mixed shipping order waits for both direct partner packages and Ravan3D's shipment. Customers see the consolidated quantities, production stages and direct package tracking. The portal shares only the shipping fields necessary for a paid, accepted direct assignment.

## Partner invoice and settlement ledger

Open Partner invoices on an assignment to submit a CAD invoice. Include the supplier's reference and enter manufacturing, setup, shipping, rework and cancellation charges separately in cents. The supplier reference is unique within that partner. The invoice records the submitted charge breakdown independently of the customer price.

Staff with `manufacturing.finance.manage` review invoices, record disputes and approve eligible charges. For an approved invoice, staff record external payments and partner credit notes by date, amount and reference. Partial payments reduce the outstanding balance. A credit note against a paid invoice records a partner credit balance when appropriate. Record a payment only after it has been made through the existing business process. Staff can apply available credit from an approved invoice to the outstanding balance of another approved invoice for the same partner. The transfer changes the two invoice balances. Payments and approved expenses still reflect the original settlement records.

The assignment shows estimated versus approved manufacturing expense. Printing partners and authorized staff can open Partner financial history to review balances and recent invoices. Partners see their own invoices and settlement records.

Open Partner invoices on an issued assignment to download its purchase order PDF. Staff need the assignment permission. Portal users can download documents for their company's portal assignments. The PDF uses the assigned quantity and the supplier cost snapshot, including setup and shipping. It shows the completion estimate or the offer's lead time, payment terms and manufacturing instructions. The purchase order excludes customer prices and retail margins. Assignments created before migration 0065 use the partner's configured terms at first document issuance if their assignment lacks payment terms.

In Partner financial history, select the inclusive UTC date range and download a partner statement PDF. Statements show opening and closing net balances, outstanding invoices and available credits. Invoice approval and withdrawal use the date of the recorded decision. Settlements and credit notes use their effective dates, and transfers use their recorded UTC date. A transfer appears on both affected invoices and nets to zero for the partner. A statement is a snapshot at first issuance for its period. Repeated downloads return that PDF, including when ledger entries are subsequently posted. Staff can use the partner financial history for the latest balances.

Configure the purchase order and statement prefixes under Commerce > Financial documents. Existing document numbers and files remain fixed when these settings change.


## Reassign partner-priced work

Staff with `manufacturing.reassign` can choose **Replace allocation** after a rejection or eligible cancellation. Enter the reason and select a capability for the same allocation quantity. A replacement for partner-priced work must meet the approved technology, material, finish, color, dimensions, region and destination. A fresh approved partner quote can supply the replacement cost.

The replacement preserves the customer quotation and order totals. Confirm dispatch and delivery of any existing packages through the shipment workflow before resolving an allocation with recorded shipments.

## Manufacturing model formats

Shared quotation and assignment models remain available as private GLBs. A shared, approved version dimensioned in millimetres can also be exported as binary STL when it passes closed-edge and solid-volume checks. The STL preserves the coordinates stored on that version. Customer and partner pricing are unaffected, and the same invitation, assignment and review checks apply to both formats.


## Assignment messages

Open Messages on an assignment to communicate with its printing partner. Staff access requires `manufacturing.messages.manage`. Portal users see conversations for assignments issued to their own partner. The unread count is saved per account and clears through the newest loaded message when that account opens the thread. Use Load earlier messages to view previous replies.

Quality inspections can record a measured weight in grams and the size of the weighed sample. When the sample count is supplied, the inspection shows the computed weight per unit. The count cannot exceed the assigned quantity. Earlier inspection weights without a sample count remain available as recorded.

The staff fulfillment queue on Manufacturing assignments lists paid made-to-order catalog items, customized catalog items and Studio models together. Filter by order type or stage and open the order to manage its allocations. The queue derives assignment, production, handoff and shipment progress from the underlying records. Pending or full refunds place an order on payment hold and prevent new allocations.

Inspections can also record actual production duration for the assignment cycle in whole seconds. Staff can record independently verified measurements in a separate staff inspection. A staff record preserves the original partner report and the customer?s accepted quote.

The staff assignment view displays the frozen Studio estimate alongside the current cycle's latest passing staff measurement, when available. A newer staff rework decision removes the comparison until another passing report is recorded. A unit weight difference is shown only when the inspection recorded a sample count. The measured cycle duration is shown separately from the quoted per-item printing time.
