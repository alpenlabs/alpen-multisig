-- ASM v0.6 changed the signing messages of cancels and Safe Harbor address updates. Signatures made
-- for ASM v0.5 no longer verify, and uploads to a bundle with such signatures would fail.
DROP TABLE asm_admin_bundles;

-- The new name stops a v0.5 coordinator that still runs during the update from adding such bundles.
CREATE TABLE asm_bundles (
    id TEXT PRIMARY KEY,
    role TEXT NOT NULL,
    body TEXT NOT NULL
);
