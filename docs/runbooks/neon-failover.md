# Runbook: the Neon copy, local dumps and failover

phai has one primary database, on the household server's PostgreSQL cluster
([ADR-0043](../adr/0043-postgres-only-persistence.md)). Every install writes there. Neon holds
an off-site copy, and the household server keeps 14 days of local dumps. This runbook covers
what runs on the server, how to switch the installs to Neon when the server is down, and how
to come back.

The scripts and systemd units live in [`ops/household/`](../../ops/household/).

## What runs on the server

| Unit | When | What |
| --- | --- | --- |
| `phai-neon-push.timer` | every hour at :20 | `phai-neon-push`: full `pg_dump` of `phai`, restored over the Neon copy in one transaction |
| `phai-local-dump.timer` | every day at 03:30 | `phai-local-dump`: `pg_dump` into `/var/backups/phai/phai-YYYYMMDD.dump`, files older than 14 days removed |
| `phai-ops-alert@.service` | on failure of either | sends the owner a message naming the failed unit |

A failed push leaves the previous Neon copy whole, since the restore is one transaction. The
Neon URL lives in `/etc/phai/neon-push.env` (`NEON_URL=...`, root, mode 600), never in the
repository. The unit environment may also set `SOURCE_URL=...` (a full source connection URL)
and `SOURCE_DB=...` (the local database name used when `SOURCE_URL` is unset, default `phai`).
When `SOURCE_URL` is set, the script uses it directly for the guard query and `pg_dump`; when
it is unset, the script keeps the server's `runuser -u postgres` peer-authenticated path.
Both variables come from the unit environment, never from `.env.local`.

**The push guard.** Before each push, `phai-neon-push` refuses with a non-zero exit (code 2)
when the source and destination are the same database, including the same server and database
reached through different URL credentials or query parameters, so a misconfigured push cannot
overwrite the primary. It then compares the newest write on each side (the latest
`audit_log.event_timestamp`, `transactions.updated_at` and `forecast.updated_at`).
If Neon holds a newer write, the installs have been writing to Neon, and a push would erase
those writes. The script then refuses with exit code 3, and the failure alert fires every hour
until the failback below is done.

### Install or update

```bash
sudo install -m 755 ops/household/phai-neon-push ops/household/phai-local-dump /usr/local/sbin/
sudo install -m 644 ops/household/phai-*.service ops/household/phai-*.timer /etc/systemd/system/
# edit /etc/systemd/system/phai-ops-alert@.service: NOTIFIER_USER and NOTIFY_COMMAND
sudo install -d -m 700 /etc/phai
sudo sh -c 'umask 077; printf "NEON_URL=%s\n" "postgresql://...neon.tech/neondb?sslmode=require" > /etc/phai/neon-push.env'
sudo systemctl daemon-reload
sudo systemctl enable --now phai-neon-push.timer phai-local-dump.timer
sudo systemctl start phai-local-dump.service phai-neon-push.service
journalctl -u phai-neon-push.service -n 5
```

## Restore a local dump (undo a bad write)

Stop the writers first (the bank-sync schedule and every `phai serve`), then restore the
chosen day over the household database:

```bash
sudo sh -c 'runuser -u postgres -- pg_restore --clean --if-exists --no-owner --no-privileges \
  --role=phai_owner --single-transaction -d phai < /var/backups/phai/phai-YYYYMMDD.dump'
```

Then run the grants below, start the writers again, and let the next hourly push carry the
restored state to Neon.

## Failover: the household server is down

1. Stop the writers that still run (the bank-sync schedule, every `phai serve`).
2. On every install, point `database_url` in the phai config at the Neon URL (the pooled one
   is fine), then start that install's writers again. Neon now takes the writes.
3. When the server comes back, **do not start the push**. Its guard refuses anyway, because
   Neon now holds newer writes; stop the timer so it stops alerting:

   ```bash
   sudo systemctl stop phai-neon-push.timer
   ```

## Failback: bring the Neon writes home

1. Stop every writer again (all installs now point at Neon).
2. Copy Neon over the household database and restore the grants:

   ```bash
   sudo bash -c 'set -euo pipefail; . /etc/phai/neon-push.env
     pg_dump -Fc --no-owner --no-privileges -d "$NEON_URL" > /root/phai-failback.dump
     runuser -u postgres -- pg_restore --clean --if-exists --no-owner --no-privileges \
       --role=phai_owner --single-transaction -d phai < /root/phai-failback.dump'
   ```

   ```sql
   -- as postgres, in database phai
   GRANT USAGE ON SCHEMA public TO phai_app;
   GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO phai_app;
   GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES IN SCHEMA public TO phai_app;
   ```

3. Check that both sides agree: the same row counts for `transactions`, `audit_log`,
   `account_snapshots` and `forecast`, and the same newest write (the guard's query in
   `phai-neon-push`).
4. Point every install's `database_url` back at the household server, start the writers.
5. Start the push again and confirm it succeeds:

   ```bash
   sudo systemctl start phai-neon-push.timer phai-neon-push.service
   journalctl -u phai-neon-push.service -n 5
   ```

## Drill

The whole cycle was rehearsed on two throwaway databases on the household cluster, one
standing in for the household database and one for Neon, restored from a daily dump:

- a normal push succeeded;
- after one write on the stand-in Neon, the push refused with exit 3;
- the failback restore left both sides with equal counts and the same newest write;
- the push then succeeded again.

Restoring into a database without phai's default privileges left `phai_app` without write
access, which is why the failback runs the grants explicitly.
