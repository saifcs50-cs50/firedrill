-- ─────────────────────────────────────────────────────────────────────────────
-- 003_scan_context — Phase 1
--
-- What a scan could, and could not, see.
--
-- A coverage verdict of "uncovered" means "not found in any destination
-- FireDrill could inspect". Which destinations those were, which locations it
-- was refused, and how many entries it could not read are part of that
-- finding. Without them a stored map reads "uncovered" where the truth was
-- "not allowed to look", and those are opposite findings.
--
-- JSON, because the shape belongs to fd-core and is only ever read back whole.
-- NULL means the scan predates this column, which the UI says out loud rather
-- than rendering as "nothing was blocked".
-- ─────────────────────────────────────────────────────────────────────────────

ALTER TABLE scans ADD COLUMN context TEXT;
