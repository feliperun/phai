-- Migration 046: member role for device invites.
-- The role can read and write application tables and use their sequences, but
-- cannot create schema objects or manage roles. Idempotent: the role is
-- created only when absent, and every grant/revoke can be re-applied.

DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'phai_member') THEN
    CREATE ROLE phai_member NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE;
  END IF;
END
$$;

ALTER ROLE phai_member NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE;

GRANT USAGE ON SCHEMA public TO phai_member;
REVOKE CREATE ON SCHEMA public FROM phai_member;
REVOKE CREATE ON SCHEMA public FROM PUBLIC;

GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO phai_member;
GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES IN SCHEMA public TO phai_member;

ALTER DEFAULT PRIVILEGES IN SCHEMA public
  GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO phai_member;
ALTER DEFAULT PRIVILEGES IN SCHEMA public
  GRANT USAGE, SELECT, UPDATE ON SEQUENCES TO phai_member;
