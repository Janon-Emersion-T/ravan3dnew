INSERT INTO permissions(name) VALUES ('notifications.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='notifications.manage';

ALTER TABLE studio_notifications ADD COLUMN order_id uuid REFERENCES commerce_orders(id);
ALTER TABLE studio_notifications ADD COLUMN assignment_id uuid REFERENCES manufacturing_assignments(id);
ALTER TABLE studio_notifications ADD COLUMN audience text NOT NULL DEFAULT 'customer' CHECK (audience IN ('customer','partner'));
ALTER TABLE email_outbox ADD COLUMN last_failed_at timestamptz;

CREATE TABLE notification_preferences (
    user_id uuid PRIMARY KEY REFERENCES users(id),
    order_email boolean NOT NULL DEFAULT false,
    partner_email boolean NOT NULL DEFAULT false
);

CREATE TABLE notification_templates (
    event text PRIMARY KEY,
    subject text NOT NULL,
    body text NOT NULL,
    enabled boolean NOT NULL DEFAULT true,
    email_enabled boolean NOT NULL DEFAULT false
);

INSERT INTO notification_templates(event,subject,body) VALUES
    ('order_paid','Ravan3D payment confirmed','Payment has been confirmed for your Ravan3D order.'),
    ('order_fulfilled','Ravan3D order fulfilled','Your Ravan3D order is marked fulfilled.'),
    ('refund_confirmed','Ravan3D refund confirmed','A refund was confirmed for your Ravan3D order.'),
    ('production_updated','Ravan3D production update','A manufacturing item on your order is now {status}.'),
    ('partner_assignment','New Ravan3D manufacturing assignment','Ravan3D issued a manufacturing assignment. Sign in to review it.'),
    ('partner_message','New Ravan3D assignment message','Ravan3D sent a message about an assignment. Sign in to read it.');
