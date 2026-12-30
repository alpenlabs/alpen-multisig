-- How the bundle ended according to the coordinator's ASM node, as JSON with status and height.
-- NULL if the coordinator found no outcome.
ALTER TABLE asm_admin_bundles ADD COLUMN outcome TEXT;
