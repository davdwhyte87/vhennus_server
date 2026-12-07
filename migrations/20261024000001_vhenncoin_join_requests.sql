-- Pending VhennCoin node join requests.
--
-- A node signs this request with its identity key before POSTing it to the
-- public Foundation join API. An admin reviews the row and either approves it
-- (which signs and delivers a certificate) or rejects it.
CREATE TABLE IF NOT EXISTS vhenncoin_join_requests(
    id VARCHAR(50) PRIMARY KEY,
    node_public_key VARCHAR(200) NOT NULL UNIQUE,
    network_identifier VARCHAR(128) NOT NULL,
    ip_address VARCHAR(255) NOT NULL,
    admin_port INTEGER NOT NULL,
    requested_at TIMESTAMPTZ NOT NULL,
    request_signature TEXT NOT NULL,
    status VARCHAR(20) NOT NULL DEFAULT 'pending',
    cert_serial_number VARCHAR(128),
    certificate_signature TEXT,
    issued_at TIMESTAMPTZ,
    decision_reason VARCHAR(500),
    decided_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_vhenncoin_join_requests_status
    ON vhenncoin_join_requests(status);
CREATE INDEX IF NOT EXISTS idx_vhenncoin_join_requests_public_key
    ON vhenncoin_join_requests(node_public_key);
