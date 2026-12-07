-- Stake binding for VhennCoin Foundation membership.
--
-- A validator stake is paid from the stake wallet configured on the node. The
-- join request is signed by the node identity key and carries that stake
-- address, so the Foundation knows which wallet to verify on chain. The wallet
-- may be any address; the node does not need its private key.
ALTER TABLE vhenncoin_join_requests
    ADD COLUMN IF NOT EXISTS stake_address VARCHAR(80) NOT NULL DEFAULT '';
ALTER TABLE vhenncoin_join_requests
    ADD COLUMN IF NOT EXISTS stake_amount VARCHAR(80) NOT NULL DEFAULT '0';

ALTER TABLE vhenncoin_nodes
    ADD COLUMN IF NOT EXISTS stake_address VARCHAR(80) NOT NULL DEFAULT '';
ALTER TABLE vhenncoin_nodes
    ADD COLUMN IF NOT EXISTS stake_amount VARCHAR(80) NOT NULL DEFAULT '0';

CREATE INDEX IF NOT EXISTS idx_vhenncoin_join_requests_stake
    ON vhenncoin_join_requests(stake_address);
CREATE INDEX IF NOT EXISTS idx_vhenncoin_nodes_stake
    ON vhenncoin_nodes(stake_address);
