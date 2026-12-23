-- Migration 046: drop the write-only audit log (ADR-0045).
-- Nothing ever read it. Idempotent: guarded DROP TABLE.

DROP TABLE IF EXISTS audit_log;
