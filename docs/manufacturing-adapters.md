# Manufacturing partner adapter contract

Manual and portal assignments are available from Manufacturing assignments. Implement a provider-specific adapter only after Ravan3D selects a provider and obtains its API contract and sandbox access. The adapter is a transport for Ravan3D requests, approved quotations, assignments and shipment records. Staff approval still governs binding manufacturing work.

## Linking a provider

1. Provision a connection for a single partner and environment. Store the provider name, account reference and capabilities alongside the connection. Use an allowlisted provider endpoint and enforce a request timeout.
2. Store each credential encrypted using a deployment-managed key, a unique nonce and authenticated context containing the provider, partner, environment and credential version. Store the credential version on queued work so rotation and replay can be reconciled. Redact secret values from response payloads, logs and diagnostics.
3. Test the connection through the provider's documented read-only identity or capabilities operation. Verify the returned account and environment before enabling outbound work.

## Outbound operations

Exchange quotation requests and approved manufacturing models using only the formats and access mechanism the provider documents. Pass the manufacturing specification, partner-visible terms and appropriate delivery fields. Keep Ravan3D retail prices, competing quotations and unrelated customer details private.

Use the quotation invitation UUID or assignment UUID as the local operation key. Persist the external quotation or order reference with the partner connection, operation kind and local key. Retain the immutable outbound specification and an attempt history. Resolve a retry by checking the recorded external reference or the provider's documented idempotency key before making another binding request. Keep uncertain creation outcomes in reconciliation until the provider confirms the result.

## Incoming events and polling

Verify signatures over the unchanged webhook bytes using the documented algorithm, timestamp tolerance and endpoint credential for the connection. Reject events for a different tenant or environment. Persist a provider event ID under the connection before applying a transition. Handle replays transactionally and preserve the existing assignment transition rules when events arrive out of order.

Use polling when the provider supports status retrieval without webhooks. Map documented remote statuses to existing assignment and shipment transitions. Keep unknown values available for staff review. Preserve the provider reference, event time and received time. Scope approved model and shipment access to the connected partner.

## Retries and reconciliation

Retry transient network errors and provider rate limits with bounded backoff and jitter. Respect documented retry headers. Leave authentication errors, rejected payloads and unsupported operations for staff review. A job that may have created an external order must be reconciled before attempting creation again.

Use staff reconciliation to link a verified existing provider reference and refresh its state. Check account ownership, local key and immutable commercial terms before attaching it. Record the staff actor and what changed. Reconcile cancellation and partial fulfillment before replacing a manufacturing obligation.

## Verification

Use a loopback provider fixture for request shapes, credentials redaction, event verification, duplicate deliveries, late transitions, rate limits and uncertain submission. Run the provider's sandbox credentials and webhook endpoint separately before enabling binding operations. Provider connections, job execution and provider-specific API calls are pending implementation in the application.
