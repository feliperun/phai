---
type: ADR
id: "0044"
title: "One user-level daemon on port 4317, no root"
status: active
date: 2026-12-23
---

## Context

ADR-0040 made a root LaunchDaemon on port 80 the single production `phai serve`, for the short URL (`http://phai.localhost`) and for other devices on the LAN. In practice:

- The server only binds `127.0.0.1` (ADR-0036), so port 80 never served the LAN.
- Only root can restart a root daemon. Self-update is off for it (`--no-auto-update`), so it kept running an old version for days after a release while a second, user-level agent on 4317 was current.
- The root daemon executed a user-writable binary, which ADR-0029 accepted as a risk.

## Decision

**`phai serve` runs as one launchd user agent on port 4317.** `phai serve install` never asks for admin rights, refuses ports below 1024, and has no `--system` flag. `phai serve` uses the same port by default, and the native desktop app opens `http://localhost:4317`.

## Options considered

- **User agent on 4317** (chosen): the owner, or an agent working for them, can install, restart and remove it without a password, and it updates itself. The URL carries a port number.
- **Keep the root daemon and add a restart helper**: keeps the short URL, but adds a privileged component to solve a problem that only the privileged port creates.
- **Port 80 redirect (pf) to 4317**: keeps the short URL, but needs root to set up and is lost or broken by system updates.

## Consequences

- The port-80 lock file and its takeover protocol are gone. launchd owns the only long-running process, and a second `phai serve` on the same port fails to bind with a message that points at the running one.
- A Mac with the old root daemon keeps running it until it is removed. `phai serve install` detects it and prints the two commands.
- The agent runs only while the user is logged in. That is enough for a loopback-only app.
- The browser opens only when `phai serve` is started from a terminal, not on every launchd restart.
- Supersedes ADR-0040 and ADR-0029.
