# Creation Studio

## Operation

The Studio is served at /studio/ and is linked from the Shop and customer account. It uses the existing Axum router, verified customer sessions, administrator RBAC and PostgreSQL database. The AI Control Center is at /admin/studio/. Collection orders use the existing order tables and manual cash confirmation.

Start a project with text, one image, several views, an imported model or a request for human design. A product page can also start a project from a catalog product and selected variant. Save the product's customization rules and select **Offer advanced modification in Creation Studio** to enable that action. The Studio snapshots the source specification and can display the original published Shop preview in the project. The original product, model and ordinary customization workflow stay available independently.

Customers can edit the specification in metric or imperial units. The server stores whole millimetres, grams and CAD cents. Select attachments in the assistant form to discuss images without a written message. For Tripo image and multiview generation, images determine provider geometry. Written instructions still enter the safety and staff-review records. Text-to-3D uses the saved design fields and any explicit instructions, within Tripo's prompt length limit. The structured budget field stays out of the Tripo prompt. Multiview accepts front plus one or more distinct left, back and right views.

Explicit confirmation is the default. An administrator can select hybrid mode to show a confirmation prompt when the design assistant marks a design ready. Automatic mode additionally supports a customer opt-in on each text project. It queues only when the assistant identifies an explicit generation request with no image references, the saved specification contains product name, intended use and functional requirements, and a free allowance and both provider budgets are available. The existing mandatory safety check still runs before submitting to Tripo. Manual generation supports free allowances and staff-granted credits. Monitoring and viewing an existing job, restoring a version and creating a locally scaled version never submit a paid provider task. New provider results wait for staff review before becoming available to customers. Staff can request changes, reject a model, or approve it for quotation.

The viewer supports orbit, pan, zoom, six viewpoints, orthographic and perspective projections, an optional grid and model bounds, fullscreen and visual material settings. Customer previews are visual assets. A preview setting does not change the mesh or guarantee a printable result.

## Provider setup

Set the following environment variables for the Rust process. Keep them outside the repository.

| Variable | Use |
| --- | --- |
| DATABASE_URL | PostgreSQL connection, with permission to apply migrations when the application starts |
| APP_URL | Exact website origin, used for mutating browser requests and email links |
| BIND_ADDR | Optional listen address, defaulting to 127.0.0.1:3000 |
| COOKIE_SECURE | Keep secure cookies enabled for HTTPS. Use false only for isolated HTTP development |
| STUDIO_MASTER_KEY | Base64 encoding of 32 random bytes used to encrypt provider credentials |
| SMTP_HOST, SMTP_PORT, SMTP_USERNAME, SMTP_PASSWORD, SMTP_FROM_EMAIL | Existing mail outbox transport |
| AUTH_MFA_KEY | Existing staff MFA encryption key, independent of Studio provider credentials |

Generate the master key with a cryptographically secure password manager or operating-system random generator. Back it up separately from the database. Losing it makes existing active and retained provider keys unreadable. To change it, pause new provider activity, settle queued and ambiguous operations, and replace provider credentials under the new key before resuming. There is no automatic master-key re-encryption job.

1. Sign in as Super Admin, open **AI Control Center**, and expand provider configuration.
2. Add the OpenAI and Tripo keys, re-entering the staff password for each change. The page shows only whether a key is configured.
3. Use the connection check to retrieve the configured OpenAI model metadata or read the Tripo account balance. These checks create no generation tasks.
4. Set daily, monthly and per-customer limits plus the per-operation reservation. Values are CAD millionths. For example, 1,000,000 represents CAD 1.00. Derive the reservation from your own provider rates and billing exchange assumptions. Set OpenAI input and output rates in CAD millionths per million tokens. A provider with zero budget cannot accept a billable operation.
5. Enable the providers and the desired generation methods. Configure an operational alert email address. Customers can manage completion and failure email preferences inside the Studio.

OpenAI uses the Responses API with strict JSON schema, low-detail image inputs, a bounded summary and separate text/image moderation. The assistant's instructions and raw provider credentials are never returned to customers. Design fields are validated after model output. Output cannot write commerce, allowance or permission fields. Every Tripo operation checks its exact bounded prompt/specification and attached images through OpenAI moderation and a fail-closed structured safety classification before submitting. Administrators can add blocked terms without changing the mandatory classifier. Uncertain cases remain eligible for staff-led design intake. Staff review the generated geometry before exposing a preview or issuing a manufacturing quote.

Tripo uses the v3 generation, file-upload and task-status APIs. The adapter sends the output of a single supported operation, uploads references as private tokens, and requests a standard untextured model. Task output downloads accept only the pinned HTTPS CDN hosts, disallow redirects, cap response size and validate geometry before storage. A provider deployment using a different CDN host requires a reviewed allowlist change.

Reference documentation

- [OpenAI Responses and structured outputs](https://developers.openai.com/api/docs/guides/structured-outputs)
- [OpenAI text and image moderation](https://developers.openai.com/api/docs/guides/moderation)
- [Tripo v3 task lifecycle](https://developers.tripo3d.ai/en/docs/quick-start)
- [Tripo uploads](https://developers.tripo3d.ai/en/docs/files)
- [Tripo image and multiview parameters](https://developers.tripo3d.ai/en/docs/generation-multiview-to-model/standard)

## Processing an approved model

Enable **Retopology**, **Texturing**, **Print format conversion**, or **Smart UV** in the Tripo provider settings, then set each operation's credit price. Customers can open **Process this approved model** on an approved Studio version, consent to sending the private model to Tripo, and review the credit charge. Compatible processing promotion codes reduce eligible credit charges. Model processing draws from available credits and preserves the generation allowance.

Retopology produces a triangle mesh and accepts a target of 500 to 20,000 faces. Texturing accepts a description of the intended finish. The worker uploads the approved GLB using a private file token, checks the operation against the mandatory safety policy, and uses the existing job and credit ledgers. A completed job branches from the selected source version and requires independent staff review. Local fixtures verify request shapes and the retopology lifecycle. Live provider verification requires configured OpenAI and Tripo credentials. [Tripo retopology](https://developers.tripo3d.ai/en/docs/mesh-decimate), [Tripo texturing](https://developers.tripo3d.ai/en/docs/models-texture)

Print format conversion accepts STL and standalone 3MF with a longest side of 1 to 10,000 mm. Studio requests the conversion in metres and checks the returned geometry in millimetres. The worker saves a GLB preview and the separate export under the same result version. The customer can download the export after approval. A subsequent review that withdraws approval closes the download. The review and provider cost remain visible to authorized staff. [Tripo format conversion](https://developers.tripo3d.ai/en/docs/models-convert)

Smart UV unwraps an approved model with up to 80,000 triangles. Customers can choose whether Tripo should bake the model's existing textures onto the new UV layout. Studio checks that the returned model has finite texture coordinates for each vertex, then sends the new version for review. [Tripo Smart UV](https://developers.tripo3d.ai/en/docs/mesh-uv)

A model version shows its source version. **Start a branch** creates a new current version using the selected model and its saved specification. The branch shares the private model file and goes through its own review before manufacturing or digital sale. Use **Compare models** to view any two versions you can preview and choose a baseline. The paired viewers frame each model independently and offer shared orientation controls. The comparison table gives actual stored dimensions, triangle counts, area, volume estimates and mesh checks. Measurements show their recorded units, with numeric differences available where the units match.

**Rotate this model** applies a 90°, 180°, or 270° turn about the selected axis to an approved GLB. Studio saves a new version and updates the saved design dimensions for models measured in millimetres. Rotation preserves the mesh data and materials, uses no provider credits, and requires a new review.

Enable **Print check** in the Tripo settings to check an approved model at an intended longest side of 1 to 10,000 mm. The report records watertightness, non-manifold elements and the share of surface below 1 mm when Tripo can measure it. The result is saved on the source version without spending generation credits or changing manufacturing approval. Studio still runs its usual safety checks before submitting the private model. [Tripo print check](https://developers.tripo3d.ai/en/docs/mesh-print-autofix)

Enable **Print repair** separately and configure its Studio credit price. Repair uses the same intended print size. If Tripo returns a validated repaired GLB, the result becomes a new version with a printability report and awaits staff review. If Tripo confirms completion without a model or a charge, Studio saves the report on the source version and releases the reserved credits. Inconsistent responses are held for reconciliation.

## Allowances and recovery

Authorized staff can configure paid credit packages and billing tax rules in **AI Control Center → Generation credit sales**. The bank transfer instructions come from the shared delivery policy. Customers choose a package and Canadian billing address, review its price and tax, then place a Studio credit order. An approved tax rule is required for the selected province. There are no default service tax rates. Stripe uses the existing isolated sandbox configuration.

Orders issue purchased credits only when staff confirm receipt of the bank transfer or the backend verifies Stripe payment. Retries use the existing payment identities and create one credit grant. A package can be public or restricted to one customer account, with its own price. The package can set a validity period starting when payment is confirmed. Manual generation uses the free allowance before these grants. Automatic generation requires a free allowance. Staff can set the free allowance to expire 1 to 3,650 days after email verification. Recurring allowances renew only until this cutoff. A customer-specific window supersedes the default and clearing it restores the default. Purchased, granted and membership credits continue to use their own expiry dates. Staff can load and update individual limits for model jobs per day and per project, and assistant conversations per day. The daily limits use UTC and include unsuccessful submitted jobs. A zero limit turns off that activity. Blank fields inherit the applicable Studio defaults.

A full refund is available before any credit from the package is spent or reserved. A pending refund suspends the grant. A failed or cancelled Stripe refund releases the hold. Customers see refund status on the existing order. In **Generation credit prices**, administrators can set default or customer-specific credit charges for text, image, multiview and fresh-candidate regeneration. A free allowance still covers one generation when available. Paid pricing is reviewed before submission. Reservations can span multiple credit grants and are released together. Prices for additional Tripo processing will need to be configured when those operations are supported.

Staff can configure fixed credit reductions or percentage reductions for paid AI generation and regeneration in Commerce → Promotions. Generation credit codes use dedicated scopes so fixed credit units and CAD discounts stay distinct. Customers can enter compatible codes before confirming the reviewed charge. The Studio uses the free allowance first when available. A discounted operation still passes the normal safety and provider budget checks. A canceled operation releases its code reservation when the Studio releases the job's credits.

## Professional design and digital licenses

Staff configure consultation, fixed, hourly, revision and minimum rates under **Professional design pricing**, then select fee components when issuing a professional quote. An accepted quote can become one design order or a deposit and balance. The deposit must clear before a balance order is offered. The balance reuses the deposit's billing address and the remaining tax from the original quote. Bank transfers and the existing Stripe sandbox share the normal order confirmation flow. A deposit can be refunded in full before a balance order is placed.

Set reviewed provincial tax rules in **Professional design billing taxes**. Design and digital license rates use separate treatment. The same bank transfer instructions and hold period serve both flows. Missing taxes prevent purchase.

For an approved version, set the digital policy, license terms, max downloads and validity days, then upload a private GLB deliverable. The project owner can review and purchase that license from the version. The deliverable is separate from the preview file and customer access requires a paid entitlement. **Licensed downloads** shows the purchased terms and remaining access. Downloads are limited and expire from the date of payment. A full refund suspends access while pending and revokes it on success. Failed Stripe refunds restore access. Public digital marketplace listings remain open.

The default is one lifetime free generation per eligible verified customer. Recurrence can be a calendar day, week, month or year in UTC. Policy changes apply to the applicable historical debit window. Individual overrides take precedence over the default allowance, bounded by provider and platform limits. Staff may grant additional credits with an expiry or leave the expiry blank. Reservations, spending and releases are auditable ledger events. Studio suspension does not change the customer's Shop account.

OpenAI reservations and Tripo reservations are recorded before any live request. Estimates and reservations are distinct from provider-reported credits and foreign-currency charges. Accepted Tripo tasks with no verified billing detail retain their configured CAD estimate for accounting. The finance screen reports Studio collection revenue and recent provider usage. Contribution profit needs actual manufacturing expenses and cost attribution.

In AI Control Center, set **Assistant language** to `auto` to follow the customer's language, or enter a locale such as `fr-CA`. Templates add staff guidance by project intake method. Required questions map to Studio specification fields and stay visible before generation until those fields are answered.

Set the default assistant conversation token limit per project and the maximum output tokens per reply in the same settings. A project can inherit the default, set its own limit, or use zero for unlimited conversation tokens. The API counts the input for capped conversations before submitting a response request. Actual token usage replaces the reservation on success. Uncertain usage retains its reservation until staff reconcile it. This conversation cap leaves mandatory safety checks and provider spending limits in place. [OpenAI response input token counts](https://developers.openai.com/api/reference/resources/responses/subresources/input_tokens/methods/count)

The persistent worker bounds active jobs and retries status polling and asset downloads with backoff. It does not automatically resubmit a Tripo creation request after a timeout, invalid acknowledgement or restart during submission. For a reconciled task, use the verified Tripo task UUID to continue polling. Release a job with no task ID only after confirming it was never submitted. Provider rejection before acceptance releases the generation reservation. A terminal failure after provider acceptance preserves spending records. Staff can inspect the task, model and status history in the project. Finance permission is required to see provider amounts and accounting estimates. Finance staff can restore the customer credit with a reason or settle an uncertain non-generation usage entry after checking provider records. Uncertain outcomes remain visible in operational alerts.

## Files and review

Studio uploads and generated assets are stored as private database blobs, served through authenticated routes with private no-store caching. Customer ownership and staff review permissions are checked on every request. Accepted uploads include PNG/JPEG references, self-contained GLB, binary STL and triangular OBJ without external materials. Image decoding is bounded to 2 MiB and 2560 pixels per axis. Model uploads are bounded to 12 MiB and 160,000 triangles. Binary STL and OBJ are converted into GLB before storage. External-resource GLBs and compressed meshes needing external decoders are rejected. Paths and archives are not accepted. Staff must review uploaded shapes before local dimensional edits can produce a new version.

Project deletion hides eligible records immediately. The periodic retention worker purges private blobs and messages after the configured interval and retains accounting references. Projects associated with outstanding jobs, commercial records or qualifying service requests are protected. Project duplication copies the specification without sharing private files. Versions and quotation snapshots are immutable. Restoring a version changes the active model and restores its specification. Customers can delete an inactive local version with no child version, review, generation job, service request, order line or digital policy. Deletion releases the private file when its last version reference is removed.

## Professional services and manufacturing

Customers can request professional design or request a manufacturing quotation for a selected version. Staff can assign a permitted designer by account ID, maintain private notes, exchange customer-visible messages and upload a revision. Review the actual model and approval status before quoting. The service-pricing screen stores consultation, fixed, hourly and minimum fees, revision terms and estimated timing. Staff determine the final quote.

Configure material density, feed rate, printer dimensions, shell, infill, support/waste percentages, material and labor costs, minimum price and margin under **Material and printer estimates**. The formula uses triangle-volume analysis and axes scaled to the requested physical dimensions. It calculates material mass from volume and density. Mesh analysis reports edge closure, degeneracy and strict non-coplanar face crossings on models up to 10,000 triangles within a fixed candidate-pair budget. The scan covers crossings through face interiors. Staff review covers coplanar overlap, contact cases and meshes outside the scan budget. Newly analysed meshes with confirmed crossings have no solid-volume estimate. [Triangle intersection reference](https://web.stanford.edu/class/cs277/resources/papers/Moller1997b.pdf) Formula estimates are provisional. Staff can request a separate slicer estimate for an approved closed version whose geometry is measured in millimetres.

An accepted, current manufacturing quote tied to a staff-approved version can become an existing Ravan3D cash-on-collection order. The customer reviews the current collection policy, tax and price. The server makes one order per accepted quote and uses the existing cash-confirmation and collection workflow. Orders preserve the Studio quotation and model version. Digital configuration records price, license and future download restrictions. No paid digital entitlement is issued by this build.

## Permissions

| Permission | Scope |
| --- | --- |
| studio.review | Customer project access, private assets, staff messaging and assignment, model reviews and quotations |
| studio.configure | Studio, service, assistant, provider, materials and digital eligibility settings |
| studio.credentials | Credential replacement/removal and connection checks, with current password for changes |
| studio.allowances | Individual limits, suspensions and grants |
| studio.finance | Usage, alerts, reconciliations and credit restoration |
| catalog.manage | Enable advanced modification on an existing product |
| orders.manage and payments.confirm | Existing cash-on-collection confirmation |

Migrations grant the new Studio permissions to Super Admin. Production roles receive only the permissions assigned through existing role management. Email verification is enforced by the existing account policy. Studio source limits use the connected peer address. A reverse proxy that terminates connections shares the source bucket unless deployed with a reviewed trusted-proxy mechanism. The application does not trust arbitrary forwarded addresses.

## Migrations and verification

- 0009 adds Studio projects, private files, jobs and credit accounting, provider credentials, model versions, review and notification records.
- 0010 adds the Studio-to-collection order bridge, material and professional policy tables and digital eligibility records.
- 0011 adds persistent operational alerts and source rate-limit buckets.
- 0012 adds optional safety terms, editable prompt suggestions and customer notification preferences.
- 0013 records retention completion and defines which private versions are eligible for deletion.

Use PostgreSQL 15 or newer and a disposable PostgreSQL database for tests. Studio's database tests enable providers only within isolated fixtures served by a local mock. The test-only endpoints are not compiled into the production Rust build.

1. Run cargo fmt --check, cargo clippy --locked --all-targets and cargo build --locked.
2. Set DATABASE_URL to isolated PostgreSQL and STUDIO_MASTER_KEY to a Base64-encoded disposable 32-byte test key. Run cargo test --locked -- --include-ignored.
3. Start the application on 127.0.0.1:43180 against a database named studio_smoke. Bind mail configuration to an isolated local test listener or a closed local port. Do not use live provider keys.
4. Set STUDIO_SMOKE_PSQL to psql's path and run node scripts/studio-smoke.cjs. It refuses databases outside the expected local smoke fixture. Optionally set STUDIO_SMOKE_MFA_KEY to the same disposable value as the server AUTH_MFA_KEY to exercise staff login, TOTP replay rejection and credential replacement. For the optional browser check, set STUDIO_SMOKE_BROWSER to a loopback Chromium DevTools endpoint started with a disposable browser profile.
5. Run node --check on project JavaScript and git diff --check.

## Professional design revisions

Staff with Studio review permission can assign a designer and publish a numbered revision from an uploaded project version. Customers can privately preview the shared model, compare it with the previous revision, and approve, reject with reasons, or request changes. Decisions apply to the latest revision and are recorded once. A final candidate requires an approved geometry review, customer approval, and a separate staff completion action. Published versions are retained. A completed design can create a manufacturing request tied to its approved version, with duplicate conversion requests returning the existing request.

Invite designers using the **Studio Designer** staff role. They sign in through the assigned-design link on the staff login page and work at `/admin/studio/designer/`. The role grants only `studio.design.assigned`. Studio reviewers manage assignments from the project request, including revocation by clearing the designer ID. Assignment changes replace the form's concurrency token and immediately block subsequent request, download, and upload calls by the former assignee.

Customers choose which source model and reference image to share at intake. Existing requests without an explicit source-sharing record grant no designer access to the source model. Designers can download shared source and reference assets, read design requirements and feedback, and upload a numbered private revision. Uploads use the existing model validation and storage limits and leave the customer's active version in place. A final candidate still needs staff geometry approval before the customer can approve it. The initial design does not consume a revision. Each subsequent published version consumes one revision. A new request snapshots the global allowance and per-revision rate, with an optional customer allowance override for future requests. Staff with `studio.allowances` can adjust a request's available units or rate with an auditable reason. Changing a rate leaves existing quotations unchanged.

Studio reviewers can issue an additional revision quotation under the existing professional design payment flow. The customer must accept the quotation and complete payment before those units become available. Additional quotations do not replace the original design quotation. A recorded refund removes any unused eligibility covered by that payment while preserving previously published revision history. A customer can request private digital licensing for a completed design and confirm that they have permission to authorize delivery. Staff review the distribution rights, configure the digital policy and terms on the final version, and authorize conversion. Conversion takes the deliverable from the approved version's GLB. The owner purchases the license through the existing digital checkout, and downloads follow its payment, expiration, and download-count rules. The private conversion does not grant permission to publish the design on the public catalog.

## Scope boundaries

### Supported cylinder-side personalization

Use surface placement to wrap printable text or a logo onto a supported regular cylinder. The geometry worker verifies that the source is an axis-aligned solid cylinder with matching cap rings. It bounds the wrap width, checks end and backing clearance, and verifies the added or removed material. Raised relief and engraving use the same private preview and reviewed new-version workflow as planar relief. Tilted cylinder sides, tapered cylinders, curved shells, and arbitrary convex or concave surfaces remain review-assisted. If a placement fails, use the professional design option to send the selected source model and placement details.

### Wall-thickness diagnostics

The wall-thickness panel samples inward rays at up to 128 positions on a closed millimetre mesh. It reports the smallest usable measurement, coverage, and the number of samples below the chosen threshold. Staff can view the coordinates of thin samples. The worker marks low coverage, thin measurements, and multiple boundary shells for review. Multiple shells alone do not distinguish separate parts from internal cavities. Sampling can miss narrow or unsampled features, and the report cannot certify a global minimum thickness. If the worker cannot verify the input mesh, use professional review.

### Hollow rectangular solids

Studio can turn an approved, axis-aligned rectangular solid into a shell with a centered circular opening on its base. Set the wall thickness and opening diameter, preview the shell, and save it as a new version for review. The worker verifies the original shape, remaining wall dimensions, cavity and opening volume, and the exported mesh. The resulting geometry drives subsequent volume, weight and slicing estimates. Review the opening and drainage requirements for the intended production process. Other shapes and custom opening placements go through professional design review.

### Traced artwork controls

For SVG, PNG, and JPEG contour relief, preview the extracted outlines before placing the logo. PNG and JPEG support luminance thresholding, inversion and removal of small connected foreground regions. Simplification and minimum-feature filtering apply in millimetres after scaling. Choose one numbered disconnected component to apply its outline and holes independently. Numbering runs left to right, then bottom to top. Selection preserves the component's scale. SVG authoring layers and photographs remain review-assisted.

### Selected mesh parts

Tripo mesh completion can process all parts or up to 16 named parts from an eligible reviewed segmentation. Studio lists part names from the stored GLB, validates each selection against that version, and submits the original segmentation task ID with the selected part names. AI completion and quick hole filling retain the existing completion price, customer price overrides, budget and credit controls. Results become a private child model awaiting review. Expired segmentation tasks require a fresh segmentation. [Tripo Mesh Complete](https://developers.tripo3d.ai/en/docs/mesh-complete)

### Automatic reference generation

Manual mode requires the normal generation confirmation. Hybrid mode guides the customer to confirm after the assistant finds the design ready. In automatic mode, an opted-in image or multiview project can request generation from the design conversation. The customer selects the generation views and explicitly requests generation with that message. Image generation needs one uploaded reference. Multiview generation needs a front view and at least one other distinct view.

Automatic submission needs fulfilled readiness questions, an available free allowance, enabled providers, available budgets and moderation approval. Paid credits still require manual confirmation. Repeated inputs reuse the matching job, and ambiguous submissions stay in staff reconciliation. Staff can define global or creation-method-specific readiness questions. The method-specific wording takes precedence for a shared specification field.

### Version labels and history

An editable project can assign names and descriptions to visible versions. Compare operations and versions using their source lineage, timestamp and review status. Version details are updated separately from the model file and its approval record. A stale version-details editor must reload after another update. The Studio also checks the current project revision when restoring from the workspace. Duplicating as a branch shares the immutable model file and starts a separate review history.

### Model preview controls

Use the standard camera views, projection, wireframe, grid and bounds independently. A saved millimetre model can show physical dimensions and a configurable centered build plate for the preview. Preview appearance has its own undo, redo and restore controls. Preview colour, finish and plate settings do not update the model or its manufacturing specification.

### Manufacturing estimates

Catalog customization and Studio use the same estimation module. Catalog customization uses the configured reference weight, duration, and retail price scaled to the requested dimensions. The catalog preview file is not assumed to be manufacturing geometry. Studio uses mesh volume, surface area, material parameters, and the selected options. Versions normalized to millimetres supply their physical bounds. Other versions need target dimensions.

Studio uses a completed slicer estimate for duration and material consumption only for the same physical version and a compatible single-color FFF profile, with matching density, infill and shell settings and no support allowance. Otherwise it uses the formula. A staff-approved weight takes precedence for part weight. Slicer material consumption includes the configured waste allowance and is separate from the part weight.

Quotations freeze the estimate, applicable material rates, and matching slicer profile at issuance when the model can be estimated. The quoted price comes from the staff or partner pricing workflow and remains fixed when estimation settings change. Internal manufacturing costs are excluded from customer checkout data. Actual production measurements and component-level cost aggregation are still separate from this estimate.

### Managed manufacturing profiles

Staff configure an estimate material and its density in Material and printer estimates. A manufacturing profile adds a compatible technology, material specification, available swatches and finishes, per-item premiums and the maximum number of selectable colors. The same swatch can appear in different material profiles. As a separate control, the viewer's preview color and visual finish change only the render.

Customers can save manufacturing choices on a specific staff-approved millimetre version, including an extracted component version. The Studio validates the selected material profile, swatches and finish and counts partners with an individual offer that supports the full palette and color count. Staff configure available colors and simultaneous color capacity per partner offer. They can also record the achievable tolerance and minimum printable feature. Discovery, invitation, ranking, approval and assignment evaluate the applicable capabilities. An offer without tolerance or feature-size data does not qualify for an explicit requirement in that field. Staff still review uncertain geometry and complete the existing approval process.

Formula estimates use the measured millimetre geometry of the selected version, its configured material density and print assumptions, and the selected per-item premiums. Staff-issued quotes preserve the request's saved manufacturing choices and premiums. Changes to the palette or pricing do not alter an issued quote.

### Tripo mesh segmentation and completion

Staff can enable **Mesh segmentation** and **Mesh completion** separately and enter an operation-specific credit price. The capability switches are disabled after migration 0080. A price, configured Tripo and safety credentials, and adequate provider budgets are required before customer submission.

Segmentation uploads an approved GLB through a private Tripo file token, then submits the documented part-segmentation request with the chosen granularity and connectivity setting. Studio checks the returned GLB for named mesh parts and stores it privately as a new version for staff review. Completion accepts a reviewed segmentation from the same provider credential within the local seven-day eligibility window. It submits the segmentation task ID and the chosen AI completion or quick hole-fill mode. The current Studio workflow completes all parts. Credits, submission recovery and review use the existing processing ledger. [Tripo segmentation](https://developers.tripo3d.ai/en/docs/mesh-segment) [Tripo mesh completion](https://developers.tripo3d.ai/en/docs/mesh-complete)

Local loopback fixtures exercise these documented requests and state transitions. Live processing needs configured credentials and a separate authorized provider verification.

### Solid geometry edits

Open **Edit solid geometry** on an approved millimetre model. Choose a box, cylinder or another approved millimetre model version from the same project. Set the tool's centre and rotation in model coordinates. A cylinder starts along the local Z axis. A second model uses its saved coordinates with the requested offset and rotation. Add material, cut or drill, or keep the intersection. The private preview renders the computed geometry. Saving creates an immutable child version for staff review and uses zero AI credits. The generated mesh carries geometry only. Use professional design when a job requires the original textures or material assignments.

The worker uses the Apache-2.0 Manifold Rust port pinned to `0.19.10` and the Cargo lockfile. It runs once per request in the application executable's dedicated worker mode, with a cleared environment and bounded pipes. It creates no temporary files. Windows Job Objects cap process memory at 512 MiB and Linux uses a 512 MiB address-space limit. The parent terminates timed-out jobs after 12 seconds. The shared Studio geometry gate permits two concurrent edits. Each input model is capped at 8 MiB and 4,000 triangles, and output at 512 KiB and 8,000 triangles. [Manifold documentation](https://manifoldcad.org/docs/html/)

Sources and results must pass closed-edge, winding, volume and bounded crossing diagnostics. The tool must overlap the source in volume. Results must form one solid and pass independent validation after conversion to GLB. Empty intersections, disjoint additions, split results and unchanged geometry are rejected. These operations leave manufacturing approval and printability review in the existing workflow.

**Mirror, duplicate or set units** previews and saves a reflected model, a unit conversion, an offset copy, or one disconnected part. Mirroring uses a coordinate plane through the origin. Unit conversion preserves the GLB mesh buffers and scales a unitless source from millimetres, centimetres, metres, inches or feet. A duplicated model places a second mesh beyond the original bounds along the chosen axis with a gap. Extract a component by number, ordered by its minimum X, Y and Z positions. Extraction accepts 2–16 disconnected positive-volume components. Mixed or nested shells with internal cavities require review. The version viewer offers a wireframe toggle alongside its solid and material previews.

### Printable relief on a selected flat face

On an approved millimetre solid, open **Printable text** or **Printable logo**, choose **Pick a flat face**, and open the model. Drag to rotate and click or tap the placement centre. Set the dot pitch, relief depth and rotation, then preview the resulting geometry. The existing rectangular-solid top placement is also available.

The Manifold worker checks that the selected point and outward normal belong to the mesh. It tests the whole artwork footprint for continuous backing and clearance, including a 1.5 mm margin around the artwork and at least 1.5 mm behind an engraving. Jobs can use flat and angled faces, including flat end caps on cylinders. Curved sides, thin walls, nearby obstructions and artwork that crosses an edge require professional design review. This path supports up to 180 active dots per edit.

### Printable logo contours

On an approved millimetre solid, choose **Trace contours** under **Printable logo**. Select an SVG, PNG or JPEG, confirm artwork rights, set its longest side, and preview the extracted contours. Place the design on a flat face, choose raised or engraved relief, and preview the solid edit before saving a new version. The extraction generates closed outlines for printable geometry. The separate texture operation changes the visual material.

Raster extraction accepts images up to 512 by 512 pixels and 256 KiB. It thresholds luminance and removes transparent or thresholded backgrounds. Use the light-area option to reverse the threshold selection. Multiple closed regions and interior holes can be preserved. Photographs and noisy or complex artwork may exceed the contour or printability limits.

SVG extraction accepts a bounded subset of monochrome filled paths, polygons, rectangles, circles and ellipses. The server parses these as geometry and rejects active content, external references, strokes, transforms and unsupported elements. The preview renders extracted contours from numeric coordinates. Unsupported SVGs can be described in a professional design request. A PNG or JPEG reference can be attached through the professional design workflow.

### Managed outline fonts

Staff with Studio configuration permission can upload a single-face TrueType or OpenType outline font under 2 MiB, record the license and source, and confirm customer fabrication rights. Uploaded fonts start disabled. Enable a font to show it in the customer typeface menu. Disabling it prevents further edits with that font. Studio serves display names and identifiers to customers. The original files and license records stay private.

Select an enabled typeface under **Printable text**, enter up to 32 characters across three lines, choose the size, letter spacing and alignment, and pick a flat face. The current renderer supports mapped ASCII glyphs and selected Latin, Greek and Cyrillic letters. The outline extractor preserves counters such as the hole in an O and creates raised or engraved geometry. Very small disconnected strokes or accents, missing glyphs and text requiring complex-script shaping may require professional design. No AI credits are charged. Dot matrix remains available.

Migration 0079 adds the private outline-font library. To run the optional font HTTP and Edge smoke fixture, set `STUDIO_SMOKE_PRINT_FONT` to a local Noto Sans TTF licensed under SIL OFL 1.1. The test font is not included in the repository. [Noto Sans license](https://github.com/google/fonts/blob/main/ofl/notosans/OFL.txt)

### Printable text on rectangular solids

Open **Printable text** on an approved GLB version with millimetre dimensions. The built-in dot-matrix lettering supports A–Z, digits, spaces and hyphens, up to 16 characters. Set the dot pitch, relief depth and offsets from the centre of the top face. **Preview printable text** generates and displays the actual edited mesh privately. **Save printable version** creates a new version that requires staff review. The source stays available, and neither action uses AI credits.

The local mesher supports raised dots and engraved pockets on axis-aligned rectangular solids. It leaves a minimum 1.5 mm edge margin and a minimum 1.5 mm floor under recessed text. These limits are geometry checks. Use staff and partner manufacturing review to confirm process-specific requirements. For other shapes or lettering, request professional design from the placement panel. The request records the source version and placement instructions.

**Printable logo** uses the same rectangular-solid workflow. Upload a PNG up to 24 × 24 pixels and confirm permission to use the artwork. Opaque black pixels become raised dots or recessed pockets. Transparent pixels and opaque white pixels leave the surface flat. Adjust pitch, depth, offsets and quarter-turn rotation before previewing. Artwork requiring vector tracing, JPEG interpretation, or a different surface can go to professional design. PNG or JPEG references submitted with that request stay private and are linked to the source version and instructions.

**Position this model** moves an approved millimetre GLB by explicit X/Y/Z offsets, centres its bounding box at the origin, or centres X/Z and sets the lowest point to Y=0 for build-plate placement. Saving creates a new version for review. The mesh buffers, material data and dimensions are preserved. The viewer still frames the model for inspection independently of its saved coordinates.

The Tripo v3 API documents separate segmentation, mesh completion, rigging and animation operations. Segmentation is a candidate for assisted part selection. Part geometry still needs local validation and manufacturing review before use. [Tripo v3 endpoint index](https://developers.tripo3d.ai/en/docs/introduction) · [Segmentation contract](https://developers.tripo3d.ai/en/docs/mesh-segment)

Automatic generation applies to eligible text projects. Image and multiview jobs require explicit confirmation and the selection of reference views. Archives outside supported model formats, arbitrary mesh edits, external glTF dependencies, additional provider conversions, alternate providers and browser push are outside the current implementation. Human design intake handles unsupported changes. Browser push activation would require HTTPS, service-worker registration, a VAPID key pair protected as application secrets, expiring push subscriptions and explicit user consent.

This implementation does not sell credits, take Stripe payments, grant digital downloads, or calculate actual manufacturing profit. Production verification of the provider contracts requires provisioned provider accounts, an active encrypted key, enabled spending limits and a controlled provider verification window. SMTP delivery requires a real configured mail relay.

## Customer estimate visibility

In AI Control Center, load a customer in the override form to set their estimate visibility. Total shows quantity and price. Basic adds dimensions, estimated weight and print time. Detailed adds model volume and estimated material use. Use global setting clears the override. These controls change the displayed estimate fields and leave the amount, saved quotes, private supplier costs and margin data untouched.

## Membership benefits

Staff with the Memberships permission can configure tiers and assign a tier to a customer in Commerce → Memberships. Leave the spending floor blank for a manually assigned tier. When a customer has no manual assignment, the highest-priority qualifying tier applies. Qualification uses settled CAD order totals less successful refunds. Disabling a manually assigned tier pauses its benefits until the tier is enabled again or staff update the assignment.

The Shop cart and its collection and delivery quotes apply the active tier's discount to catalog items. Members can view their current tier under Account → Membership. Studio issues the configured credit allowance on its first qualifying access each calendar month, using UTC for both issuance and expiry. An assignment change does not issue a second grant in the same month.

## Stripe test subscriptions

Commerce → Memberships accepts an optional Stripe Price ID, its CAD price in cents and a monthly or annual billing interval. Configure an active, fixed-price test Price, with a Stripe Tax product code and sandbox tax registration where applicable. Checkout verifies the Price before redirecting, collects a billing address and enables Stripe Tax. Enable the existing Stripe test payment settings with a test key that can read Prices and Invoices, create and retrieve Checkout Sessions, and retrieve and update subscriptions. Configure the existing webhook endpoint for `checkout.session.completed`, `checkout.session.expired`, `invoice.paid`, `invoice.payment_failed`, `invoice.voided`, and `customer.subscription.created`, `customer.subscription.updated` and `customer.subscription.deleted`. Set the event version to `2026-12-16.endive`. [Stripe subscription webhooks](https://docs.stripe.com/billing/subscriptions/webhooks)

An eligible paid invoice unlocks benefits for its covered period. The Stripe return link alone gives no access. Manual assignment takes priority over payment, followed by spending qualification. A paid invoice can fund one Studio grant, which expires when the paid billing period ends. The calendar-month limit applies across all membership sources. Account → Membership offers cancellation at period end and resumption while the subscription is open. An unpaid renewal does not extend the covered period. Staff with the payment reconciliation permission can refresh an unresolved subscription from Commerce → Memberships. Enter the customer account UUID and, if Ravan3D did not save it, the test Checkout Session ID from Stripe. Recovery checks that the session belongs to the original enrollment and imports a valid paid invoice once. Members can preview a change to a differently priced tier or billing interval, including the Stripe proration and next-invoice estimate. A five-minute preview fixes the proration timestamp and Stripe must confirm the associated paid invoice before Ravan3D changes benefits. Annual plans issue at most one allowance per UTC calendar month. A failed charge keeps the previous paid benefits through their covered period. Enable Stripe's hosted invoice page for the account payment link. Staff can view and reconcile paid invoices and issue sandbox refunds from Commerce → Memberships. See [subscription refund operations](checkout-payments.md#subscription-invoice-history-and-refunds). [Stripe pending updates](https://docs.stripe.com/billing/subscriptions/pending-updates)


## Model upload formats and diagnostics

Studio accepts GLB, self-contained glTF JSON with embedded buffers and JPEG or PNG images, binary and ASCII STL, triangular OBJ, and core 3MF meshes and assemblies. Studio stores the accepted mesh as a private GLB. Embedded glTF buffers and images are repackaged without fetching dependencies. Core 3MF imports preserve the build placements and convert declared units to millimetres. Models with externally linked geometry, unsupported required 3MF extensions or unhandled manufacturing operations require a supported export or professional review. [3MF Core Specification](https://github.com/3MFConsortium/spec_core/blob/master/3MF%20Core%20Specification.md)

Version geometry shows dimensions, triangle count, surface area and an estimated solid volume when the edge checks support it. New versions also report boundary edges, non-manifold edges, inconsistent winding and degenerate triangles. These are preliminary mesh checks. Manufacturing approval and confirmed production measurements remain separate records.

## Optional slicer estimates

Set the server environment variable STUDIO_PRUSA_SLICER_BIN to the absolute path of an approved local PrusaSlicer 2.9.4 executable. On Windows use prusa-slicer-console.exe. Studio configuration can enable and revise typed profiles for bed size, nozzle, layer, filament and infill parameters. Staff with model-review permission can send an approved model to the local queue. A queued estimate pins the selected profile revision.

The worker exports a private STL, applies a fixed FFF command, and bounds worker concurrency, runtime and output size. It stores the reported duration and material mass. The working files are removed after each attempt. Estimates are available in the staff project history. Customer prices, staff approval and manufacturing status use their existing workflows. The fixed-command fixture and an official PrusaSlicer 2.9.4 Windows console build passed local verification. The approved 60 × 8 × 35 mm box produced a 2,340-second estimate and 8,090 mg of material. PrusaSlicer rejected a point-down tetrahedron that could not extrude its first layer. Deployment needs its own approved local executable and printer profiles. [PrusaSlicer CLI parameters](https://github.com/prusa3d/PrusaSlicer/blob/version_2.9.4/src/libslic3r/PrintConfig.cpp)

An approved model review can record an approved weight per unit in grams. A manufacturing quotation stores the approved weight at issuance. Later reviews update the model review history while existing quotations retain the original value. Customer target weight, formula estimates, approved weight and partner inspection measurements come from separate records.

Approved models can be exported from their version card as GLB or embedded glTF. Verified closed millimetre meshes up to 10,000 faces also support binary STL, triangular OBJ and standalone core 3MF. These three formats carry geometry only. GLB and embedded glTF retain supported scene data and textures. Versions sharing a source with completed professional designs or enabled digital licenses use the licensed download workflow.

The Studio sidebar keeps the credit balance, credit packages, licensed downloads and order list accessible without opening a project. Each project lists its latest 20 related orders, with customer-visible production quantities where available. Order links open the existing order detail with payment and shipment information.

Credits and activity shows up to 50 recent grants, current grant revocations and job reservations, usage and restorations. Free allowances and paid or granted credits are labelled separately.
