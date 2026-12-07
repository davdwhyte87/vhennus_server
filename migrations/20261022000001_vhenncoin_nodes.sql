-- VhennCoin permissioned network membership.
--
-- Every node that the Foundation has approved is recorded here. The certificate
-- is issued and signed by the Foundation (one of four admin keys); this table
-- stores the public key, IP, serial number and raw signature so the admin can
-- audit and revoke entries later.
CREATE TABLE IF NOT EXISTS vhenncoin_nodes(
    id VARCHAR(50) PRIMARY KEY,
    node_id VARCHAR(128) NOT NULL UNIQUE,
    ip_address VARCHAR(255) NOT NULL,
    admin_port INTEGER NOT NULL DEFAULT 7001,
    public_key VARCHAR(200) NOT NULL UNIQUE,
    network_identifier VARCHAR(128) NOT NULL,
    certificate_signature TEXT NOT NULL,
    cert_serial_number VARCHAR(128) NOT NULL,
    issued_at TIMESTAMPTZ NOT NULL,
    status VARCHAR(20) NOT NULL DEFAULT 'approved',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_vhenncoin_nodes_status ON vhenncoin_nodes(status);
CREATE INDEX IF NOT EXISTS idx_vhenncoin_nodes_ip ON vhenncoin_nodes(ip_address);

-- Local Foundation blacklist. A revocation is broadcast to every online node;
-- this table is the Foundation's own copy and the audit trail.
CREATE TABLE IF NOT EXISTS vhenncoin_banned_nodes(
    id VARCHAR(50) PRIMARY KEY,
    node_id VARCHAR(128) NOT NULL,
    ip_address VARCHAR(255) NOT NULL,
    public_key VARCHAR(200) NOT NULL,
    network_identifier VARCHAR(128) NOT NULL,
    cert_serial_number VARCHAR(128) NOT NULL,
    reason VARCHAR(500) NOT NULL DEFAULT 'revoked',
    signer_public_key VARCHAR(200) NOT NULL,
    revocation_signature TEXT NOT NULL,
    revoked_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_vhenncoin_banned_public_key ON vhenncoin_banned_nodes(public_key);
CREATE INDEX IF NOT EXISTS idx_vhenncoin_banned_ip ON vhenncoin_banned_nodes(ip_address);
