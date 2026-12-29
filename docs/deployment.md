# Deployment and recovery runbook

Use a disposable environment for candidate acceptance. Production activation requires a separate owner decision and the [external activation checklist](external-activation.md).

## Build and configure

- Build the approved commit with `cargo build --locked --release`. Rust 1.101 is the verified toolchain. Install a native C/C++ toolchain and CMake for the locked `manifold-rust` 0.19.10 dependency. Run geometry worker fixtures on the target platform.
- Use PostgreSQL 15 or newer. PostgreSQL 18 is the fixture version. Set `DATABASE_URL` and verify the database target before starting the binary. Startup applies the compiled SQLx migrations before listening.
- Start the executable in the deployment directory containing the matching `public/` tree. Studio assets, private evidence, and issued financial documents are database-backed. Include them in database backups and restrict direct database access.
- Bind `BIND_ADDR` to a private listener such as `127.0.0.1:3000`. Set `APP_URL` to the canonical HTTPS origin. Terminate TLS at the proxy and preserve the request host and origin. Leave secure cookies enabled outside isolated HTTP fixtures.
- Provide a high-entropy `AUTH_MFA_KEY` string and a Base64-encoded 32-byte `STUDIO_MASTER_KEY` through the secret store. Preserve these across upgrades and restores. Plan a separate, verified migration before changing encryption keys.
- Configure SMTP with `SMTP_HOST`, `SMTP_PORT`, `SMTP_USERNAME`, `SMTP_PASSWORD`, and `SMTP_FROM_EMAIL`. The application connects using STARTTLS.
- For operational slicing, point `STUDIO_PRUSA_SLICER_BIN` to the trusted PrusaSlicer 2.9.4 CLI. Use the console executable on Windows. Configure a printer profile and verify a representative private model. The geometry worker runs from the application executable. Commerce, Studio and mail workers start with the service.
- Run the application under a dedicated service identity, capture stdout and stderr in restricted logs, and monitor readiness, queue age, and reconciliation failures.

## Changeover

1. Record the commit, artifact checksum, database migration version, and backup location. Restore a recent backup into an isolated rehearsal database and test the upgrade with external dispatch disabled.
2. Stage the new executable and static assets together. Keep the prior artifacts. Confirm proxy connectivity and supported upload sizes in rehearsal.
3. In an authorized window, stop traffic and workers for the earlier revision. Take a recoverable database backup and start the new revision. Inspect migration output and check that `GET /api/health` identifies Ravan3D and `GET /api/ready` returns HTTP 204.
4. Verify public pages, staff sign-in and MFA, a private preview, and an order read. Inspect pending jobs, reconciliation and the migration ledger before restoring traffic.

## Backup and rollback

Take a PostgreSQL custom-format backup with `pg_dump --format=custom --file=<backup-file>` using protected client connection configuration. Encrypt the resulting archive for storage. Back up public assets and record the secret versions needed to decrypt restored data. Rehearse with `pg_restore --exit-on-error --dbname=<disposable-database> <backup-file>`. Verify restored record counts, private file access, MFA, and issued documents. Agree backup frequency, retention, and point-in-time recovery with the infrastructure owner. [pg_dump](https://www.postgresql.org/docs/18/app-pgdump.html) · [pg_restore](https://www.postgresql.org/docs/18/app-pgrestore.html)

If acceptance fails, keep the candidate out of service. Restart the previous artifacts only after checking compatibility with the migrated schema. Otherwise restore the pre-upgrade backup into a separate database, verify it, and route the previous revision to it. If writes reached the upgraded database, preserve it and reconcile the writes, payment events, and outbound work before switching traffic. Reconcile ambiguous external submissions before retrying.
