ALTER TABLE sessions ADD COLUMN staff_authenticated boolean NOT NULL DEFAULT false;
UPDATE sessions SET staff_authenticated=true WHERE mfa_verified=true;
DELETE FROM user_mfa WHERE enabled_at IS NULL;
