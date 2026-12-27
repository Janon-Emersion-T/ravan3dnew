# Printing partners

Ravan3D coordinates orders and its external printing partners carry out production. The directory in Commerce → Printing partners is restricted to staff with `manufacturing.partners.manage` through existing staff authentication and MFA.

1. Add a company with its primary contact, priority, payment terms and quality standards. Set availability when it can accept new work.
2. Add each operating location and set the Canadian provinces or territories it serves. Configure shipment to Ravan3D, direct shipment or collection per location.
3. Add each capability at the corresponding location. Record printing technology, material, color, surface finish, build dimensions, CAD setup, unit and shipping costs, minimum quantity, turnaround and restrictions.
4. Record performance observations for quality, punctuality, reliability and rework. Staff can review the 50 most recent observations for a partner.

Availability can be switched off at the company, location or capability level. Partner costs and contacts are visible to authorized staff.

## Manual production work

Staff with `manufacturing.assign` can open a paid order in Commerce and follow the Manufacturing assignments link. Only lines requiring production are eligible. Select an available capability and a delivery destination, then record the assignment. The order keeps its existing retail price and inventory records. Staff assignment records retain the partner's estimated charge at issuance.

Record confirmations and progress received from the partner through acceptance, printing, quality review, readiness and completion. Record a reason for rejection or cancellation to release the line for reassignment. Recording an assignment creates a staff work record.

## Partner portal

Under Printing partners, staff with `manufacturing.portal.manage` grant portal access to an existing verified account by email. Each account belongs to one printing partner. Disable its portal access to revoke visibility and downloads.

Staff can choose the portal channel when assigning a paid order line. The partner signs in at `/manufacturing/partner/` to accept or reject its own assignment. Staff may explicitly share a reviewed Studio GLB, when available. The download opens after partner acceptance and closes if the job is cancelled, the order is fully refunded, or the file loses approval. Retail prices, customer projects and unrelated partner records stay outside the portal.

Partner quotations, shipment tracking and invoices remain open. External provider integrations require a documented provider contract.
