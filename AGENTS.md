# stop

Live terminal system monitor, from phone portrait to desktop. Bare `stop`
opens the dashboard; explicit report commands remain noninteractive. There is
no daemon or native iOS collector.

This file is for agents and contributors working in this repository. It records
only rules that are hard to infer from the code and README — keep it that way,
and put design history and planning in project docs instead. README.md owns
the user-facing contract.

## Checks

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo build --release
```

When a change touches packaging metadata, also run
`bash scripts/check-package.sh` to verify the packaged install.

## Non-obvious rules

- **Resize and dashboard state** (`src/monitor.rs`, `src/monitor/state.rs`):
  resizing must never reset collection or rebind the selected process. Layout
  code only projects the history, selection, and focus state owned by
  `state.rs`; it must not recreate that state to fit a new size.
- **Process identity** (`src/collector.rs`, `src/collector/acquire/`,
  `src/identity.rs`): reacquire backend process records on every sample.
  sysinfo caches names across exec, and its macOS reuse check rounds birth
  times to seconds, so that cache is never strong identity. Correlate
  processes only by observation scope + PID + native birth ID. `start_time`
  is a display timestamp, and unavailable identity must stay unavailable —
  never fabricate a token or fall back to PID-only matching.
- **CPU warm-up** (`src/collector.rs`): immediate commands must not implicitly
  wait for a CPU baseline. Only CPU sorting, explicit `--cpu`, and sampling
  (which uses its own cadence) may measure CPU.
- **Unknown values** (`src/collector.rs`): keep unreadable facts unknown.
  sysinfo reports some unreadable values as zero; preserve `None`, nullable
  fields, and `unavailable` reasons instead of inventing values. Inventory
  must not collect detail-only fields.
- **Sampling** (`src/cmd/sample.rs`, `src/runtime.rs`): bind the target PID
  before applying other filters, stream points without retaining them (except
  to assemble final JSON), and skip missed schedule slots after slow output.
  Long waits must handle interruption and closed consumers.
- **Ports** (`src/ports.rs`): report a port owner only when its present birth
  ID equals the observed process's birth ID, within the observed scope. On
  platforms without native discovery, return the explicit
  unsupported-platform error.
- **Broken pipes** (`src/output.rs`, `src/main.rs`): propagate output I/O
  errors instead of swallowing them, so `main` can map broken pipes to the
  correct exit behavior.

## Repository conventions

- `Cargo.lock` is intentionally not committed: dependencies resolve fresh
  (see `.gitignore` and CI). Do not commit it without a maintainer decision.
- Do not bump the version, tag, publish, or create a GitHub release without
  maintainer approval. No AI attribution in commit messages.
