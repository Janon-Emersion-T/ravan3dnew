# Platform completion matrix

This matrix tracks the numbered consolidated brief. A partially delivered section is marked **Incomplete**. The existing Creation Studio and collection guides cover the original brief's workflows in more detail.

- Studio settings and intake use `src/auth/studio/`, `public/studio/` and `public/admin/studio/`. See [Creation Studio](creation-studio.md) for migrations, provider configuration, permissions and verification.
- Checkout, payment and refund work uses `src/auth/checkout.rs`, `src/auth/orders.rs`, `src/auth/payments/`, `public/shop/` and `public/admin/commerce/`. See [Collection payments and refunds](checkout-payments.md) for configuration, safety boundaries, dependencies and operator steps.
- Canadian delivery uses migrations 0017–0018, the shared cart, `src/auth/addresses.rs`, `src/auth/delivery/`, the account address book and Commerce administration. See the [Canadian delivery operator guide](canadian-delivery.md).
- The Rust tests use local PostgreSQL and loopback providers. The HTTP fixture exercises authenticated commerce and Studio endpoints without a live payment or AI request.
- The webhook signing secret test uses disposable fixture data. The Stripe connectivity check, hosted redirect, real sandbox webhook delivery and Stripe refund funds movement still require external sandbox verification.

| Section | Status | Coverage and gap |
| --- | --- | --- |
| 1. PROJECT INFORMATION | Implemented and verified | Repository, branch, and baseline verified in Git. |
| 2. MANDATORY MACRO-PHASE EXECUTION | Incomplete | Verification and delivery performed for the implemented work. The full execution scope remains open. |
| 3. EXISTING IMPLEMENTATION TO PRESERVE | Implemented and verified | Commerce and Studio regression suites passed against disposable PostgreSQL. |
| 4. Complete all creation methods | Incomplete | Text, image and multi-image adapters, GLB/OBJ/STL intake, scaling, catalog references and human design intake exist. Advanced uploaded-model processing remains open. |
| 5. Automatic and hybrid generation | Incomplete | Migration 0015, Studio conversation and generation handlers, project opt-in and the AI Control Center. Automatic eligibility and duplicate requests tested. Image-based jobs still require confirmation. |
| 6. Complete OpenAI design intelligence | Incomplete | OpenAI Responses, summaries and strict validated specifications exist. Readiness implemented. Configurable language, required questions, templates and per-project token controls remain open. |
| 7. Complete Tripo processing capabilities | Incomplete | Text, single-image and multiview mock contracts are covered. Tripo retopology, texturing, conversion and other advanced processing remain open. |
| 8. Expanded model format support | Incomplete | Private GLB, binary STL and triangular OBJ intake exist. Expanded formats and conversion remain open. |
| 9. Deterministic model customization | Incomplete | Reviewed deterministic dimensional scaling exists. Printable text, logo and arbitrary geometry changes remain open. |
| 10. Model version management | Incomplete | Model list, restore, dimension comparison and eligible deletion exist. Branching and richer comparisons remain open. |
| 11. Generation allowance system | Incomplete | Free allowances and grants are reserved transactionally. Additional expiration and policy rules remain open. |
| 12. Individual customer configuration | Incomplete | Individual free allowances, daily spending cap, grants and suspension exist. Service-specific prices and limits remain open. |
| 13. Paid generation and credit purchases | Incomplete | Migration 0020 sells configurable credit packages through the shared orders. Verified payment grants credits once and unused full refunds revoke them. Public and customer-specific packages support independent prices. Supported text, image, multiview and regeneration credit charges and customer overrides are implemented. Prices for additional provider operations still depend on those operations. |
| 14. Unified payable architecture | Incomplete | The shared order and payable system covers catalog collection, shipping, Studio quotes, approved catalog customization quotes and paid credit packages. Professional design fees and project-owner digital licenses now use those same payments. Monthly subscription invoices use the shared Stripe webhook endpoint and still need integration with the financial documents and reporting workflows. |
| 15. Payment gateway architecture | Incomplete | Hosted Stripe sandbox and cash on collection integrate with the existing order system. Other manual methods and method restrictions remain open. |
| 16. Stripe integration | Incomplete | Signed Checkout events, idempotency, expiry, reconciliation and amount-based sandbox refunds are implemented. Subscription invoice events are covered by local fixtures. External Stripe verification and dispute handling remain open. |
| 17. Payment provider administration | Incomplete | Test toggle, connection check, per-order payment events and reconciliation use Commerce administration. Secrets are deployment-managed. In-app credential rotation and additional settings remain open. |
| 18. Unified shopping cart | Incomplete | Existing cart supports catalog and variants. Unified custom and digital cart paths remain open. |
| 19. Direct customized product checkout | Incomplete | Migration 0019 lets customers accept a current staff catalog customization quote for collection through the shared order and payment records. Immediate checkout before staff approval remains open. |
| 20. Complete quotation lifecycle | Incomplete | Studio and time-limited catalog quote acceptance convert to collection orders once per quote. Broader quotation negotiations and delivery remain open. |
| 21. Complete order lifecycle | Incomplete | Collection payment, collection fulfillment, cancellation and expiry exist. Shipping and production states remain open. |
| 22. Canadian address management | Incomplete | Canadian address book, default address and immutable shipping and billing snapshots are implemented. External street deliverability validation remains open. |
| 23. Shipping configuration | Incomplete | Province and postal-prefix zones, manual carrier rates, weight-based rates and free-shipping thresholds are implemented. Carrier rating adapters and local delivery remain open. |
| 24. Packaging and shipping weight | Incomplete | Configured outer dimensions, gross and dimensional weight, maximum loaded weight and multiple per-unit parcels are implemented. Package consolidation and product-specific packaging remain open. |
| 25. Canadian tax calculation | Incomplete | Destination GST/HST/PST/QST rules, freight applicability and snapshots are implemented for physical catalog delivery. Optional Stripe sandbox Tax comparison is verified with a mock. Stripe sandbox posting and reversals now have an immutable local ledger and reconciliation. External sandbox verification, registration management and exemptions remain open. |
| 26. Shipment management | Incomplete | Staff dispatch and mark paid orders delivered. Partner assignments support multiple quantity-bounded packages with scoped dispatch and staff delivery confirmation. Customers see direct package tracking. Carrier callbacks and mixed-order shipment reconciliation remain open. |
| 27. Refund management | Incomplete | Migration 0016 adds cash and Stripe sandbox refund records, caps, history and reconciliation. Successful Stripe-Tax-checked orders queue tax reversals, including partial adjustments. Line-item-specific refunds, customer requests and approval chains remain open. |
| 28. Financial documents | Incomplete | Downloadable invoices, receipts, PDFs, numbering, branding and credit notes remain open. |
| 29. Digital product configuration | Incomplete | Reviewed private versions can sell a configured digital license to the project owner. A public digital catalog remains open. |
| 30. Digital entitlements | Incomplete | Owner-scoped entitlements use paid activation, immutable license terms, expiration, atomic download limits and refund suspension. Broader digital distribution remains open. |
| 31. Dynamic membership tiers | Incomplete | Staff can configure tier priority, catalog discounts and monthly Studio credit grants. A paid Stripe test subscription can activate the same catalog discount and credit benefits. Plan switches remain open. |
| 32. Membership assignment | Incomplete | Manual overrides and lifetime paid CAD spending qualification pass local tests. An active paid subscription takes precedence over spending qualification. Manual assignment retains priority. |
| 33. Stripe subscriptions | Incomplete | Monthly and annual CAD test plans support proration preview and invoice-driven tier changes. Local fixtures cover failed payment, replay and renewal. Staff can recover Checkout and invoice state. Staff can view paid invoice history and reconcile partial or full refunds for single-payment invoices. Qualifying spend uses net payments, and a full refund removes that invoice?s benefit and revokes its recurring credit grants. Signed refund events reconcile already-bound payment intents. In-app refund initiation, automatic binding of paid invoices, split-payment invoices and external Stripe sandbox verification remain open. |
| 34. Promotion management | Incomplete | Commerce configures catalog promo codes, dates, global and per-customer limits, membership stacking, product and account restrictions, fixed and percentage discounts, bonus credits and free delivery. Service eligibility and multiple-code stacking remain open. |
| 35. Promotion validation | Incomplete | Collection and delivery revalidate the quoted rules and reserve redemptions in the order transaction. Cancelled or expired orders release the reservation. Bonus credits issue after verified payment. Service checkout integration remains open. |
| 36. Materials | Incomplete | Retain material specifications, density and estimate inputs. Add partner-supported materials and finishes. Filament and resin purchasing are intentionally excluded by the business owner. |
| 37. Color management | Incomplete | Catalog and Studio store color values. Managed swatches, premiums and material compatibility remain open. |
| 38. Internal printer management | Intentionally excluded by business owner | Internal printer scheduling, maintenance and manufacturing resource management are outside scope. Retain print envelope and time-estimation inputs for model validation and partner matching. |
| 39. Manufacturing capabilities | Incomplete | Material-based manufacturing estimates exist. Configurable manufacturing capabilities remain open. |
| 40. Geometry analysis | Incomplete | Bounded mesh analysis and volume, bounds and closure metrics exist for supported geometry. Expanded diagnostics remain open. |
| 41. Slicer integration | Incomplete | Slicer adapters, profiles, job execution and validated results remain open. |
| 42. Manufacturing estimation engine | Incomplete | Catalog and Studio estimators exist. One shared manufacturing estimator and slicing results remain open. |
| 43. Target weight handling | Incomplete | Customer target weight and estimated geometry-derived weight exist. Approved and actual weight records remain open. |
| 44. Finished product inventory | Incomplete | Catalog finished-stock reservations and release exist. Stock movement ledgers and warehouses remain open. |
| 45. Raw material inventory | Intentionally excluded by business owner | External printing partners manage filament, resin, batches, consumption and adjustments. |
| 46. Made-to-order fulfillment | Incomplete | Made-to-order sales exist. Partner assignments and capacity coordination remain open. Internal material reservations are intentionally excluded by the business owner. |
| 47. Inventory administration | Incomplete | Catalog stock editing exists. Dedicated inventory operations and reporting remain open. |
| 48. Centralized pricing | Incomplete | Fixed catalog pricing remains available. Studio partner-based quotes calculate markup or target margin, pre-tax fee estimates, configured costs, recoverable expenses and eligible membership discounts. Service promos and reuse across other price flows remain open. |
| 49. Manufacturing cost components | Incomplete | Approved quotes freeze estimated costs. Approved partner invoice charges and credit notes give staff an assignment-level actual expense comparison. Retail and order snapshots stay independent. Report attribution remains open. |
| 50. Profitability formulas | Incomplete | The manufacturing pricing snapshot freezes estimated contribution and separates markup from margin. Actual contribution, additional service coverage and report attribution remain open. |
| 51. Customer pricing transparency | Incomplete | Studio estimate visibility has total, basic and detailed settings. Per-customer component policy remains open. |
| 52. Actual profitability | Incomplete | AI usage and collection revenue exist in the baseline. Actual profitability and cost allocation remain open. |
| 53. Complete professional design workflow | Incomplete | Professional intake, assignment, staff messages, private notes, revisions and quotes exist. Completion and approval extensions remain open. |
| 54. Professional service configuration | Incomplete | Professional pricing terms and enablement exist. Additional service configuration remains open. |
| 55. Configurable partner production workflows | Incomplete | Staff can require preparation, post-processing and packaging and control scoped partner updates. Rework, quality review and completion use recorded production transitions. Administrators can require a staff inspection decision per production cycle. Dispatch and delivery stages remain open. |
| 56. Partner assignments and fulfillment queue | Incomplete | Staff can assign paid make-to-order lines manually and reassign after rejection or cancellation. Automatic and hybrid selection, promised dates and the shared fulfillment queue remain open. Internal printer scheduling is intentionally excluded by the business owner. |
| 57. Partner manufacturing records | Incomplete | Assignments record stage changes, estimated completion and private notes. Inspection records capture measured weight and supporting photographs. Additional measurements and production documents remain open. |
| 58. Quality control | Incomplete | Staff and assigned partners can enter per-cycle inspection results and attach bounded, private photographs. Staff can require their inspection result before release or rework. Scrap accounting and quality expense reporting remain open. |
| 59. Customer order tracking | Incomplete | Customer order detail shows the current manufacturing stage and estimated completion per assigned line. Catalog orders show manual shipping tracking and direct partner packages. Ravan3D handoff tracking is reflected in the manufacturing stage. |
| 60. Complete notification infrastructure | Incomplete | In-app notifications and email outbox exist for Studio. Unified preferences and delivery tracking remain open. |
| 61. Notification events | Incomplete | Studio generation, design review and quotation events exist. Other platform events remain open. |
| 62. Browser push | Incomplete | Browser push transport and subscription lifecycle remain open. |
| 63. Unified administration navigation | Incomplete | Existing administration navigation gains Stripe configuration and order refund controls. Other sections remain open. |
| 64. Dynamic business configuration | Incomplete | Studio, provider, allowances, estimate and collection configuration exist. Other platform configuration remains open. |
| 65. Business information | Incomplete | Business identity and legal configuration remain open. |
| 66. Public website completion | Incomplete | Existing public site and Shop retained. Public content expansion remains open. |
| 67. Dynamic website content | Incomplete | Dynamic public content management remains open. |
| 68. Customer account completion | Incomplete | Customer authentication, account, orders, Studio and refund history exist. Remaining account sections remain open. |
| 69. Customer support and reviews | Incomplete | Support tickets and reviews remain open. |
| 70. AI usage reporting | Incomplete | Provider request cost and usage reporting exist. Expanded profitability and analytics remain open. |
| 71. Financial reporting | Incomplete | Order totals, payable events and amount-based refunds exist. Broader financial reporting remains open. |
| 72. Manufacturing reporting | Incomplete | Track partner performance, turnaround, quality, quoted costs and actual costs. |
| 73. Administration overview | Incomplete | Existing administration overview retained. Expanded operational and financial overview remains open. |
| 74. RBAC expansion | Incomplete | Distinct payment configuration, reconciliation and refund permissions added. Remaining RBAC subdivisions remain open. |
| 75. Sensitive operations | Incomplete | Existing staff MFA and AI credential reauthentication are preserved. Payment refund approval and step-up controls remain open. |
| 76. Application security | Incomplete | Existing account ownership checks, private uploads and source validation retained. Signed Stripe webhook validation implemented. Wider platform security review remains open. |
| 77. AI and manufacturing safety | Incomplete | Existing prompt moderation, classification and staff review retained. Expanded geometry and manufacturing safety review remains open. |
| 78. Audit logging | Incomplete | Existing audit log gains payment enablement and refund initiation. Complete platform change auditing remains open. |
| 79. Dynamic service controls | Incomplete | Database-backed Studio availability and isolated Stripe availability exist. Cross-platform controls remain open. |
| 80. Background job reliability | Incomplete | Persistent Studio generation, expiry and known Stripe Session reconciliation exist. Generalized job control remains open. |
| 81. Storage management | Incomplete | Private project files, version deletion and retention exist. Expanded storage administration remains open. |
| 82. Database migrations | Incomplete | Migrations 0014–0024 tested locally. Migrations for remaining domain features remain open. |
| 83. Backend organization | Incomplete | Payments, Stripe adapter and refunds are separate modules. Remaining platform modules remain open. |
| 84. Future mobile compatibility | Incomplete | Existing JSON interfaces and responsive frontend are preserved. Formal mobile API versioning remains open. |
| 85. Performance optimization | Incomplete | Existing pagination and lazy preview rendering retained. Comprehensive performance profiling remains open. |
| 86. SEO | Incomplete | SEO expansion remains open. |
| 87. Responsive design and accessibility | Incomplete | Studio desktop and mobile smoke checks exercised. Comprehensive accessibility audit remains open. |
| 88. Existing functionality regression tests | Incomplete | Rust regression suite and authenticated HTTP fixtures exercised. |
| 89. AI and credit tests | Incomplete | Mocked model and generation lifecycle, budget, idempotency and automatic free allowance eligibility exercised. |
| 90. Payment tests | Incomplete | Stripe Checkout mock, signature validation, cash transition guard, expiry, duplicate delivery and refund cap exercised. Signed subscription activation, renewal and cancellation pass local fixtures. External Stripe, plan changes and disputes remain open. |
| 91. Shipping and tax tests | Incomplete | Local PostgreSQL and HTTP fixtures cover packaging, destination tax, address ownership, stock, dispatch and delivery. External carrier and Stripe Tax verification remains open. |
| 92. Membership and promotion tests | Incomplete | Authenticated fixtures verify spending qualification, manual overrides, discounted checkout and a single monthly grant across concurrent Studio requests. Signed local fixtures verify paid invoice activation, concurrent replay, renewal, out-of-order status and cancellation. A loopback Stripe API verifies staff recovery, repeat reconciliation and rejection of a Checkout Session from another enrollment. Migration 0035 passed fresh PostgreSQL and existing fixture upgrades. Rust and signed HTTP fixtures cover repeated and concurrent refunds, amount caps, exact spend adjustments and invoice-scoped credit revocation. Promotion fixtures cover concurrent checkout, penny allocation, released stock and limits, bonus-credit refunds and free delivery. Service checkout, multiple-code stacking and external subscription sandbox tests remain open. |
| 93. Manufacturing tests | Incomplete | Existing geometry, weight and estimate tests exercised. Slicer and production tests remain open. |
| 94. Inventory tests | Incomplete | Finished-stock reservation and release tested. Future stock ledger tests cover finished products and variants. Raw material inventory tests are intentionally excluded by the business owner. |
| 95. Pricing and financial tests | Incomplete | Collection pricing and refund cap tested. Financial reporting and tax adjustment tests remain open. |
| 96. Security tests | Incomplete | Authentication, MFA, unauthorized private access, credential redaction and webhook authenticity exercised. Broader security testing remains open. |
| 97. Frontend and browser tests | Incomplete | Existing browser smoke covers desktop/mobile Studio, model viewer and administration. Comprehensive checkout and refund browser journeys remain open. |
| 98. Mandatory self-fix loop | Incomplete | Build, formatting, Clippy, tests, JS syntax and Git validation run for this delivery. Platform-wide verification remains open. |
| 99. Initial defaults | Incomplete | Manual Studio generation, CAD and disabled Stripe remain defaults. Defaults for unimplemented systems remain open. |
| 100. Technical documentation | Incomplete | Update in checkout and Creation Studio technical guides. Documentation for remaining modules remains open. |
| 101. Administrator operating guide | Incomplete | Operator setup and reconciliation covered for delivered modules. Remaining operator procedures remain open. |
| 102. External configuration checklist | Incomplete | Deployment requirements documented for sandbox Stripe, PostgreSQL and AI providers. |
| 103. Git workflow | Implemented and verified | Verified main and the configured remote, preserved About Us files, and pushed the verified changes. |

## Outsourced manufacturing requirements

| Requirement | Status | Scope |
| --- | --- | --- |
| 104. Partner directory and adapters | Incomplete | Staff can manage companies, contacts, Canadian service regions, locations, print capabilities, CAD prices, availability, payment terms and performance observations. Manual assignments and a scoped portal channel are available. Add automated dispatch and documented external API adapters with retry and reconciliation. |
| 105. Partner selection and quoting | Incomplete | Manual assignment checks active capability, minimum quantity, destination, known material and dimensions. A concurrent fixture verifies one live assignment per order line. Staff can invite eligible partners, compare private revisions and approve one immutable CAD quotation. Studio quotations freeze approved costs. Manual, hybrid and automatic modes rank eligible responses using configurable price, shipping, turnaround, history and priority weights. Staff approval remains required and overrides are audited. |
| 106. Partner portal and file access | Incomplete | Verified and explicitly provisioned partner accounts can accept or reject their own assignments and download staff-shared, currently approved GLBs after acceptance. Invited partners can download a shared approved quote model, revise quotations and exchange private clarifications. Partners can report progress and update estimated completion for their own accepted work. Per-cycle inspections and private photographs are scoped to assigned partners and authorized staff. Direct and internal shipments can be recorded as multiple packages. Partners see their own invoices, manual settlement entries and financial history. |
| 107. Partner fulfillment | Incomplete | Configurable preparation, printing, post-processing, quality review, packaging and rework are integrated with existing assignments. Quality inspections support measured weight and private photo evidence. Split shipments roll up into dispatch and delivery. Fully direct orders are fulfilled when every package is confirmed. Multi-partner allocation within one order line remains open. |
| 108. Partner finance | Incomplete | Itemized CAD invoices, disputes, partial external payment records, credit notes, balances, finance permissions and estimated versus approved expenses are implemented. Downloadable statements, credit transfers across invoices and consolidated reporting remain open. |
| 109. Partner verification | Incomplete | Local HTTP and browser fixtures cover staff directory access, scoped location and offer writes, validation and performance history. Assignment fixtures verify paid-order gating, idempotent retries, duplicate prevention, confidential estimated costs, state transitions and reassignment. Portal fixtures cover two-company isolation, account revocation, acceptance, approved GLB downloads and denial of access through the private Studio file endpoint. Quotation fixtures cover eligible invitations, revision replay, rejected offers, scoped clarification and atomic approval. Authenticated HTTP and desktop/mobile browser fixtures verify quote isolation, automatic re-ranking and authorized overrides. Migration 0034 was exercised through disposable PostgreSQL and all 27 Rust tests passed. Authenticated fixtures also cover configurable progress, stale revisions, scoped inspection photo uploads and downloads, and staff-gated rework. All 28 Rust tests passed with 37 migrations. Shipment fixtures cover concurrent quantity caps, scoped addresses and tracking, replay, and final delivery. Finance fixtures verify invoice isolation, disputes, concurrent settlement caps, partial payments and credit balances. All 28 Rust tests and 39 migrations pass locally. External payment reconciliation remains open. |

## Resume order

- Add in-app subscription refund initiation and automatically bind verified invoice payments so signed refund events can be correlated before staff reconciliation. Cover split-payment invoices with explicit allocation. External Stripe sandbox verification remains open.
- Add authorized reassignment of partner-priced work after cancellation or rejection. Revalidate the replacement capability against the frozen approved specification and keep the customer snapshot immutable. Then add allocation of a single line across multiple partners.
- Extend transactional promotions to approved service quotes and model sales. Add configurable compatibility for multiple codes.
- Verify the Stripe Tax journal and reversals against a configured external sandbox. External sandbox verification is independent of remaining application work.

## End-to-end acceptance

| Scenario | Current evidence |
| --- | --- |
| 1. Standard physical product | Catalog cart and cash-on-collection regressions pass. Hosted Stripe Checkout is covered by a loopback provider. External Stripe sandbox confirmation remains open. |
| 2. Customized catalog product | Deterministic estimate and accepted catalog quote-to-collection conversion pass with local fixtures. Immediate purchase before staff review and delivery remain open. |
| 3. AI-generated product | Mocked provider generation, free allowances and budgets pass. Studio quotation and collection order conversion pass with locally uploaded geometry. Live generation remains unverified. |
| 4. Paid regeneration | Credit packages and verified one-time grant issuance pass on local fixtures. Customer-specific operation charges and regeneration pricing are implemented. Additional processing operations remain open. |
| 5. Advanced modification | Existing Shop preview and professional intake pass. Advanced Tripo model processing remains open. |
| 6. Digital purchase | Private project-owner digital purchase and verified download entitlements pass local fixtures. Public product listings remain open. |
| 7. Membership | Staff tier management, customer tier display, catalog discounts and signed subscription activation, paid plan changes, failed-payment handling, renewal and cancellation pass local fixtures. External sandbox checkout and subscription refunds remain open. |
| 8. Returning customer benefits | Studio individual allowances and one monthly membership grant pass local fixtures. Paid subscription and order bonus credits share the same ledger. Catalog promotions support exact discounts and free delivery. Service promotions remain open. |
| 9. Manufacturing | Geometry and material estimates pass. Staff can configure partners and manually issue, update and reassign production work from a paid order. Provisioned partners can accept assignments and retrieve approved shared GLBs. Eligible partners can respond to private quotation requests and staff can rank and approve responses. Automatic ranking still requires staff approval. Shipment coordination, optional slicing and formal quality records remain open. |
| 10. Canadian shipping | Canadian catalog delivery now supports posted zone rates, destination taxes and manual shipment tracking. Live carrier rates, split shipments and external Stripe Tax sandbox verification remain open. |
| 11. Refund | Order-wide cash and Stripe refund accounting passes with fixtures. A Stripe sandbox refund remains externally unverified. |
| 12. Profitability | Actual margin, manufacturing attribution and financial documents remain open. |
| 13. Administrator independence | Studio settings, generation modes, Stripe test toggle and refund actions use staff controls. The remaining platform requires additional controls. |
| 14. Operational failure | Mocked AI unknown outcomes and checkout replay tests pass. Cross-platform failure recovery remains open. |
| 15. Complete regression | Implemented flows have local tests. The complete platform acceptance suite remains open. |
