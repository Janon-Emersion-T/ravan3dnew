CREATE TABLE users (
 id uuid PRIMARY KEY, email text NOT NULL UNIQUE CHECK(email=lower(email)),
 password_hash text NOT NULL, display_name text NOT NULL,
 status text NOT NULL DEFAULT 'active' CHECK(status IN ('active','suspended','disabled')),
 email_verified_at timestamptz, created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE roles (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name text UNIQUE NOT NULL, is_staff boolean NOT NULL DEFAULT false);
CREATE TABLE permissions (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name text UNIQUE NOT NULL);
CREATE TABLE user_roles (user_id uuid REFERENCES users ON DELETE CASCADE, role_id bigint REFERENCES roles ON DELETE CASCADE, PRIMARY KEY(user_id,role_id));
CREATE TABLE role_permissions (role_id bigint REFERENCES roles ON DELETE CASCADE, permission_id bigint REFERENCES permissions ON DELETE CASCADE, PRIMARY KEY(role_id,permission_id));
CREATE TABLE sessions (id uuid PRIMARY KEY, user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE, token_hash bytea UNIQUE NOT NULL, csrf_hash bytea NOT NULL, mfa_verified boolean NOT NULL DEFAULT false, created_at timestamptz NOT NULL DEFAULT now(), expires_at timestamptz NOT NULL, revoked_at timestamptz);
CREATE INDEX sessions_user_idx ON sessions(user_id);
CREATE TABLE email_verification_tokens (token_hash bytea PRIMARY KEY, user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE, expires_at timestamptz NOT NULL, used_at timestamptz);
CREATE TABLE password_reset_tokens (token_hash bytea PRIMARY KEY, user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE, expires_at timestamptz NOT NULL, used_at timestamptz);
CREATE TABLE staff_invitations (token_hash bytea PRIMARY KEY, email text NOT NULL, role_id bigint NOT NULL REFERENCES roles, invited_by uuid NOT NULL REFERENCES users, expires_at timestamptz NOT NULL, used_at timestamptz);
CREATE TABLE login_attempts (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, subject_hash bytea NOT NULL, attempted_at timestamptz NOT NULL DEFAULT now(), succeeded boolean NOT NULL DEFAULT false);
CREATE INDEX login_attempts_lookup ON login_attempts(subject_hash,attempted_at);
CREATE TABLE user_mfa (user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE, encrypted_secret bytea NOT NULL, enabled_at timestamptz, last_used_step bigint);
CREATE TABLE mfa_recovery_codes (user_id uuid REFERENCES users ON DELETE CASCADE, code_hash bytea NOT NULL, used_at timestamptz, PRIMARY KEY(user_id,code_hash));
CREATE TABLE auth_audit_logs (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, user_id uuid REFERENCES users ON DELETE SET NULL, event text NOT NULL, details jsonb NOT NULL DEFAULT '{}'::jsonb, created_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE email_outbox (id uuid PRIMARY KEY, recipient text NOT NULL, subject text NOT NULL, body text NOT NULL, attempts integer NOT NULL DEFAULT 0, next_attempt_at timestamptz NOT NULL DEFAULT now(), sent_at timestamptz, created_at timestamptz NOT NULL DEFAULT now());
INSERT INTO roles(name,is_staff) VALUES ('Super Admin',true),('Administrator',true),('Manager',true),('Sales',true),('Designer',true),('Production',true),('Inventory',true),('Finance',true),('Support',true),('Customer',false);
INSERT INTO permissions(name) VALUES ('admin.access'),('users.manage'),('roles.manage'),('staff.invite'),('audit.read'),('account.access');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p WHERE r.name='Super Admin' OR (r.is_staff AND p.name IN ('admin.access','account.access')) OR (r.name='Customer' AND p.name='account.access');
