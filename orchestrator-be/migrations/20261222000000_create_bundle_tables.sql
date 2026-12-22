-- One network per database. ASM bundles are kept permanently.
CREATE TABLE asm_admin_bundles (
    id TEXT PRIMARY KEY,
    role TEXT NOT NULL,
    body TEXT NOT NULL
);

-- Block payouts bundles that the coordinator accepted, one row per bundle. A bundle is deleted once
-- it ended (every transaction 6 deep or spent elsewhere 6 deep, or expired with none at 1..5
-- confirmations).
-- id is the bundle ID (hex SHA-256 over the sorted transaction IDs); body is the bundle file JSON.

CREATE TABLE payout_admin_bundles (
    id TEXT PRIMARY KEY,
    body TEXT NOT NULL
);

-- The Past list, kept forever: block payouts transactions with 6 confirmations whose bundle was
-- deleted. txid is hex; block_time is epoch seconds, NULL if Electrum did not say.
-- A transaction stays here even when a bundle that holds it arrives again.
CREATE TABLE payout_admin_past (
    txid TEXT PRIMARY KEY,
    block_time BIGINT
);
