# stop

Design for a portrait terminal over SSH first. Keep CPU and RAM history
and busy processes visible together at 24×9; below that height prioritize
filtering and the process list. Cover btop's monitoring jobs (CPU, RAM, GPU,
disk, network, processes) at sizes btop refuses. Bare `stop` opens the
dashboard; explicit reports stay noninteractive. No daemon or native iOS
collector. See [README.md](README.md) for the user-facing contract.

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

- **Overview layout** (`src/monitor/view.rs`): keep two arrangements of
  the same dashboard: stacked and wide. Share chart rendering and adapt
  detail to the space each panel gets, not the device. When changing the
  desktop view, check the 45×37 portrait graphs alongside the wide view
  in `src/monitor/tests.rs`.
- **Resize and dashboard state** (`src/monitor.rs`, `src/monitor/state.rs`):
  layout projects existing state. Resizing must not restart collection,
  reset history, clear a filter, or change focus or process identity. The
  collector thread owns the history timeline and publishes it with each
  reading; the UI must never gate timeline points on redraws. Check
  keyboard-height filtering in `src/monitor/tests.rs`.
- **Process identity** (`src/collector.rs`, `src/collector/acquire/`,
  `src/identity.rs`): reacquire backend process records on every sample.
  sysinfo caches names across exec, and its macOS reuse check rounds birth
  times to seconds, so that cache is never strong identity. Correlate
  processes only by observation scope + PID + native birth ID. `start_time`
  is a display timestamp, and unavailable identity must stay unavailable —
  never fabricate a token or fall back to PID-only matching.
- **CPU in shell reports** (`src/collector.rs`): only CPU sorting, explicit
  `--cpu`, and `sample` request measurement. Other reports must not wait
  for a baseline.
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
- **Report output** (`src/output/writer.rs`, `src/main.rs`): even help and
  diagnostics can block. Preserve interruptible writes and restore inherited
  descriptor flags. Propagate broken pipes from stdout so `main` can exit 0.
  See `tests/lifecycle_test.rs`.

## Repository conventions

- `Cargo.lock` is intentionally not committed: dependencies resolve fresh
  (see `.gitignore` and CI). Do not commit it without a maintainer decision.
- Do not bump the version, tag, publish, or create a GitHub release without
  maintainer approval. No AI attribution in commit messages.
