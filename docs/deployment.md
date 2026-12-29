# Deployment and recovery runbook

Use a disposable environment for candidate acceptance. Production activation requires a separate owner decision and the [external activation checklist](external-activation.md).

## Build and configure

- Build the approved commit with `cargo build --locked --release`. Rust 1.101 is the verified toolchain. Install a native C/C++ toolchain and CMake for the locked `manifold-rust` 0.19.10 dependency. Run geometry worker fixtures on the target platform.
- Use PostgreSQL 15 or newer. PostgreSQL 18 is the fixture version. Set `DATABASE_URL` and verify the database target before starting the binary. Startup applies the compiled SQLx migrations before listening.
- Start the executable in the deployment directory containing the matching `public/` tree. Studio assets, private evidence, and issued financial documents are database-backed. Include them in database backups and restrict direct database access.
- Bind `BIND_ADDR` to a private listener such as `127.0.0.1:3000`. Set `APP_URL` to the canonical HTTPS origin. Terminate TLS at the proxy and preserve the request host and origin. Leave secure cookies enabled outside isolated HTTP fixtures.
- Provide a high-entropy `AUTH_MFA_KEY` string and a Base64-encoded 32-byte `STUDIO_MASTER_KEY` through the secret store. Preserve these across upgrades and restores. Plan a separate, verified migration before changing encryption keys.
- Configure Stripe with the mode-specific values in the [payments guide](checkout-payments.md). Stripe mode binds to the application database at startup. Keep sandbox fixtures and live orders in separate databases and secret stores.
- Configure SMTP with `SMTP_HOST`, `SMTP_PORT`, `SMTP_USERNAME`, `SMTP_PASSWORD`, and `SMTP_FROM_EMAIL`. The application connects using STARTTLS.
- For operational slicing, point `STUDIO_PRUSA_SLICER_BIN` to the trusted PrusaSlicer 2.9.4 CLI. Use the console executable on Windows. Configure a printer profile and verify a representative private model. The geometry worker runs from the application executable. Commerce, Studio and mail workers start with the service.
- Run the application under a dedicated service identity, capture stdout and stderr in restricted logs, and monitor readiness, queue age, and reconciliation failures.

## Reproducible Linux build

Use a disposable Linux host with the customer server's architecture and distribution. Provision Git, a native C/C++ compiler and linker, CMake, the system CA bundle, and PostgreSQL client tools. Build on Linux so the executable and native dependencies match the host. The Rust manifest gates Windows Job Objects to Windows and the geometry worker uses `RLIMIT_AS` on Unix. Verify both a valid Manifold edit and the worker's resource limits on the target host.

From a trusted checkout containing the verified release commit, build an allowlisted source archive and a separate runtime bundle. Replace the commit placeholder with the exact verified SHA. These commands do not need production secrets or a database connection.

```sh
set -eu
revision='<verified-commit-sha>'
commit=$(git rev-parse --verify "$revision^{commit}")
work=$(mktemp -d)
git -c core.autocrlf=false archive --format=tar --output="$work/source.tar" "$commit" \
  .gitattributes Cargo.toml Cargo.lock src migrations assets public docs
mkdir "$work/source" "$work/runtime"
tar -xf "$work/source.tar" -C "$work/source"
(
  cd "$work/source"
  cargo +1.101.0 build --locked --release
  install -m 0755 target/release/ravan3d "$work/runtime/ravan3d"
  cp -R public "$work/runtime/public"
)
printf '%s\n' "$commit" > "$work/runtime/REVISION"
tar -czf "$work/ravan3d-$commit-linux.tar.gz" -C "$work/runtime" .
(cd "$work" && sha256sum "ravan3d-$commit-linux.tar.gz")
```

Review the archive listing and store the checksum with the release record. SQL migrations are compiled into the binary. The runtime bundle contains only the executable, matching public assets, and the revision marker. Keep configuration, customer files, development databases, and credentials outside the bundle.

### Verify the Linux target before activation

Record the target distribution and architecture, exact application revision, native toolchain and PrusaSlicer CLI version. On an authorized disposable Linux host, exercise a Manifold worker edit and its timeout and memory limits, a headless slice of a private model, restored private asset and financial document access, PostgreSQL startup, and the Studio, mail and commerce job loops with external dispatch isolated. Record those results separately from local implementation and Windows fixture results.

### Verify migration checksums on a restored target database

Build from a fresh checkout or the source archive so all SQL migrations have canonical LF line endings. Windows checkouts made before the line-ending rule can contain mixed or CRLF migration files. SQLx checks the exact migration bytes that were applied. A restore from such an installation can fail with `VersionMismatch` even if the SQL statements are identical.

1. Restore an authorized backup of the actual target database into an isolated PostgreSQL database. Use restricted test credentials and block outbound access to real payment, AI and mail endpoints. Keep the original backup available for a repeat restore.
2. Query the restored ledger using `SELECT version, description, success, encode(checksum, 'hex') FROM _sqlx_migrations ORDER BY version;`. Record the results in the restricted rehearsal log. On Linux, run `sha384sum migrations/*.sql` from the exact candidate build source and compare every applied version with the restored ledger.
3. On a mismatch, locate the deployed revision and exact historical build inputs. Compare their bytes with the restored checksum. Check LF and CRLF byte variants in disposable files to identify line-ending differences. Treat a checksum difference with unknown provenance as unresolved.
4. Create a separate compatibility build only from the exact historical bytes verified against every applied ledger entry, combined with the new migrations from the candidate. Retain the byte manifest, source provenance and artifact identity. If the exact inputs are unavailable, escalate to the database owner before scheduling changeover. Leave historical SQLx ledger records intact and validation enabled.
5. Start the verified build against a fresh restore. Confirm existing ledger rows retain their original checksums, the new versions apply successfully, and readiness, private files, financial totals and background jobs pass. Rehearse restoring the original backup with the previous build. A fresh database test and an upgrade rehearsal provide separate evidence.

For rehearsal, provision PostgreSQL 15 or newer with a dedicated Ravan3D database and role. Start the bundle in its own working directory with the environment described above and disposable credentials. On Linux, install a compatible PrusaSlicer 2.9.4 CLI from the approved distribution for the target architecture. Set the executable path, check its version and headless invocation, then run a bounded private slicer fixture.

In the service manager, set the bundle directory as the working directory, run the executable as the dedicated Ravan3D user, and load secrets from a restricted environment file or deployment secret store. Configure restarts on failure and use the system journal or equivalent restricted logging. Keep the application on the private listener. Proxy the public HTTPS origin to it with the host and request origin intact, with request limits and timeouts appropriate for the supported private uploads. Verify HTTPS readiness, staff MFA, asset isolation, worker jobs, SMTP, and the Stripe test webhook in the isolated environment before changeover.

## Changeover

1. Record the commit, artifact checksum, database migration version, and backup location. Restore a recent backup into an isolated rehearsal database and test the upgrade with external dispatch disabled.
2. Stage the new executable and static assets together. Keep the prior artifacts. Confirm proxy connectivity and supported upload sizes in rehearsal.
3. In an authorized window, stop traffic and workers for the earlier revision. Take a recoverable database backup and start the new revision. Inspect migration output and check that `GET /api/health` identifies Ravan3D and `GET /api/ready` returns HTTP 204.
4. Verify public pages, staff sign-in and MFA, a private preview, and an order read. Inspect pending jobs, reconciliation and the migration ledger before restoring traffic.

## Backup and rollback

Take a PostgreSQL custom-format backup with `pg_dump --format=custom --file=<backup-file>` using protected client connection configuration. Encrypt the resulting archive for storage. Back up public assets and record the secret versions needed to decrypt restored data. Rehearse with `pg_restore --exit-on-error --dbname=<disposable-database> <backup-file>`. Verify restored record counts, private file access, MFA, and issued documents. Agree backup frequency, retention, and point-in-time recovery with the infrastructure owner. [pg_dump](https://www.postgresql.org/docs/18/app-pgdump.html) · [pg_restore](https://www.postgresql.org/docs/18/app-pgrestore.html)

If acceptance fails, keep the candidate out of service. Restart the previous artifacts only after checking compatibility with the migrated schema. Otherwise restore the pre-upgrade backup into a separate database, verify it, and route the previous revision to it. If writes reached the upgraded database, preserve it and reconcile the writes, payment events, and outbound work before switching traffic. Reconcile ambiguous external submissions before retrying.
