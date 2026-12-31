# Development

The crate is named `stop-cli`; the installed command is `stop`. To install
from the current source instead:

```bash
git clone https://github.com/nijaru/stop.git
cd stop
cargo install --path .
```

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo build --release
```

To verify the published package from a clean working tree:

```bash
bash scripts/check-package.sh
```

This check needs Python 3. It builds and verifies the crate archive, installs
it into a temporary prefix, and exercises that installed binary. It does
not publish anything or replace your installed `stop`.

Development tracks stable Rust through `rust-toolchain.toml`. CI tests both
stable and the Rust 1.95 minimum on Linux and macOS. `Cargo.lock` is
intentionally ignored; each CI job resolves dependencies freshly, then uses
that graph consistently for its checks. Published crates include a generated
lockfile; `cargo install --locked` uses that release's dependency graph.
`bench.sh` compares collection modes using an already installed `hyperfine`.

## Dashboard runtime

Only the interactive dashboard starts a current-thread Tokio runtime. It
waits for terminal events, a new reading, interruption, or the deadline
for marking a reading stale. Crossterm's event stream handles the blocking
input wait. Terminal setup, drawing and restoration stay on the UI thread.

The synchronous collector owns the sampling schedule, baselines and
history. The UI publishes its latest resource demand through a watch
channel. Changing demand doesn't start a sample or reset the timeline.

Readings travel the other way through a single-slot channel. Publishing
replaces any unread snapshot instead of waiting for a slow terminal. The
UI takes ownership of the inventory so it can sort it without cloning it.
Each snapshot carries the collector's history, including skipped frames.

Closing the reading channel wakes the UI if the worker exits. On shutdown
the UI signals the collector, restores the terminal, then joins the worker
to report any collection error. An in-progress native read can still take
time to finish.
