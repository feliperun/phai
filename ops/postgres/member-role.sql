-- Group role for device invites (R4 of docs/specs/postgres-only).
--
-- Run once per database as a superuser, after the migrations:
--   psql -v ON_ERROR_STOP=1 -d phai -f ops/postgres/member-role.sql
-- It is idempotent. Members read and write the application tables and use
-- their sequences; they cannot create schema objects, manage roles or touch
-- the migration bookkeeping. A device login is then a member of the role:
--   CREATE ROLE <login> LOGIN PASSWORD '<secret>' IN ROLE phai_member;
-- Roles stay out of the migrations because the installs run pending
-- migrations with their own, unprivileged connection.

DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'phai_member') THEN
    CREATE ROLE phai_member NOLOGIN;
  END IF;
END
$$;

REVOKE CREATE ON SCHEMA public FROM PUBLIC;
GRANT USAGE ON SCHEMA public TO phai_member;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO phai_member;
GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES IN SCHEMA public TO phai_member;
REVOKE INSERT, UPDATE, DELETE ON schema_versions FROM phai_member;

-- Later migrations create their tables as the database owner, who runs them.
DO $$
DECLARE
  db_owner text := (
    SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = current_database()
  );
BEGIN
  EXECUTE format(
    'ALTER DEFAULT PRIVILEGES FOR ROLE %I IN SCHEMA public '
    'GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO phai_member', db_owner);
  EXECUTE format(
    'ALTER DEFAULT PRIVILEGES FOR ROLE %I IN SCHEMA public '
    'GRANT USAGE, SELECT, UPDATE ON SEQUENCES TO phai_member', db_owner);
END
$$;
