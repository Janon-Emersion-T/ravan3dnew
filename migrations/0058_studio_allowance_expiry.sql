ALTER TABLE studio_settings ADD COLUMN free_lifetime_days integer CHECK (free_lifetime_days BETWEEN 1 AND 3650);
ALTER TABLE studio_customer_overrides ADD COLUMN free_lifetime_days integer CHECK (free_lifetime_days BETWEEN 1 AND 3650);

CREATE VIEW studio_free_allowance_policy AS
SELECT u.id AS user_id,
       coalesce(o.free_allowance,s.free_allowance) AS free_allowance,
       s.recurrence,
       u.email_verified_at + coalesce(o.free_lifetime_days,s.free_lifetime_days) * interval '24 hours' AS expires_at
FROM users u CROSS JOIN studio_settings s
LEFT JOIN studio_customer_overrides o ON o.user_id=u.id;
