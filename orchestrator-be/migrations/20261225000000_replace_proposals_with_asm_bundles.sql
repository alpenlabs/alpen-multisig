DROP TABLE broadcast_attempts;
DROP TABLE proposal_signatures;
DROP TABLE proposals;

-- One network per database. ASM bundles are kept permanently.
CREATE TABLE asm_admin_bundles (
    id TEXT PRIMARY KEY,
    role TEXT NOT NULL,
    body TEXT NOT NULL
);
