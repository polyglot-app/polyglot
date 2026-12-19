-- V2__glossary_disk_sync.sql
-- Tracks materialized on-disk JSON files for project- and workspace-scoped glossaries.

ALTER TABLE glossaries ADD COLUMN disk_path TEXT;
ALTER TABLE glossaries ADD COLUMN disk_hash INTEGER;
ALTER TABLE glossaries ADD COLUMN disk_mtime_ms INTEGER;

CREATE UNIQUE INDEX idx_glossaries_disk_path
    ON glossaries (disk_path)
    WHERE disk_path IS NOT NULL;
