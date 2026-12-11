# stop

Build a live terminal system monitor that works from phone portrait to desktop.
Bare `stop` opens the dashboard; explicit report commands remain noninteractive.
There is no daemon or native iOS collector. README.md owns the user-facing contract.

## Checks

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo build --release
```

`Cargo.lock` is intentionally ignored for fresh dependency resolution; do not
commit it without an explicit decision. Toolchain and MSRV live in
`rust-toolchain.toml`, `Cargo.toml`, and CI. Verify the packaged install with
`bash scripts/check-package.sh` (see README Development). Version bumps, tags,
releases, and publication need maintainer approval. No AI attribution in commits.

## Layout

Entry, dispatch, and exit mapping: `src/main.rs`. Dashboard: `src/monitor.rs`
and `src/monitor/`; bounded history, selection, and focus state lives in
`monitor/state.rs`. Collection and CPU baselines: `src/collector.rs`, native
backends in `collector/acquire/`. Native identity: `src/identity.rs`. Report
commands: `src/cmd/`. Port discovery: `src/ports.rs`. Terminal rendering and
escaping: `src/output.rs`.

## Boundaries and traps

- Resizing must not reset collection or rebind a process; layout only projects
  bounded history, selection, and focus state, it does not own it.
- Reacquire backend process records: sysinfo caches names across exec and its
  macOS reuse check rounds birth times to seconds. Never use that cache as
  strong process identity.
- Correlation requires native scope + PID + birth ID; `start_time` is only a
  human timestamp. Unavailable identity must not become a fabricated token or
  a PID-only join.
- Immediate commands must not acquire a CPU warm-up implicitly. CPU sorting
  and explicit `--cpu` request one; sampling uses its own cadence.
- Keep unknown facts honest. sysinfo conflates some unreadable values with
  zero; nullable facts and `unavailable` reasons are intentional. Inventory
  does not collect detail-only fields.
- Sampling binds a PID before other filters, streams without retaining
  points except for final JSON, and skips missed schedule slots after output.
  Interruption and closed consumers must be handled during long waits.
- Port owners require equal present birth IDs; visibility is limited to
  observed scope. Other platforms return an explicit unsupported-platform error.
- Propagate I/O failures so exit mapping can recognize broken pipes.
