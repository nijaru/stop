# stop

**stop** is a live terminal monitor for CPU, RAM, GPU, disk, network, and processes.
It covers the same monitoring jobs as btop, but keeps working in terminal sizes
btop cannot use — down to 24 columns by 9 rows over SSH from a phone.
On a phone, charts stack above the process list. At 96 columns or more,
the charts move to the left and processes use the full height on the right.
Disk and network rates expand into paired histories when there’s room.

Run it on the Linux or macOS machine you want to monitor. From a phone or
tablet, connect to that machine over SSH; stop monitors the host, not the
device running your terminal app. Stop does not terminate processes.

## Install

With Rust 1.95 or newer:

```bash
cargo install stop-cli --locked
stop
```

The crate is named `stop-cli`; the installed command is `stop`. To install
from the current source instead:

```bash
git clone https://github.com/nijaru/stop.git
cd stop
cargo install --path .
```

## Live dashboard

Run `stop` in an interactive terminal. The overview fits in 24 columns
by 9 rows, with CPU and RAM sparklines and three process rows at that minimum
(two when the GPU summary is visible). Taller terminals give CPU, RAM, and GPU
their own headings and full-width histories when stacked. With room for
at least 12 processes, the overview can add a memory breakdown under RAM
and disk space under the transfer rates. If the keyboard leaves fewer rows,
the process list and filter take priority. `stty size` prints rows first,
then columns.
Resizing does not reset the charts, filter, or selection. Press `?` to
look up keys without leaving the current view.

| Key | Action |
|---|---|
| ↑ / ↓ or `k` / `j` | Move through the process list |
| Page Up / Page Down | Move one visible page through the process list |
| `/` | Filter by name, `pid:42`, or `user:alice`; ↑ / ↓ moves through matches, Enter keeps the filter, Esc cancels |
| Esc (in the overview) | Clear the applied filter |
| `s` | Cycle CPU, RAM, PID, disk read, and disk write sorting |
| `r` | Reverse the current sort; unknown values stay last |
| `p` | Pause or resume the process table and its sparklines |
| `t` | Toggle the process tree; ← folds a branch or goes to its parent, → opens it or goes to its first child |
| Enter | Inspect the selected process, command, runtime, and thread count; ↑ / ↓ scrolls |
| `h` | Cycle graph history: 60 seconds (default) → 15 → 30 → 60 |
| `g` | Expand CPU and RAM history; wide terminals also show logical CPUs and the busiest GPU |
| `c` | Show logical CPU histories, usage, clocks, thermals, power and battery where available; ↑ / ↓ scrolls |
| `v` | Inspect each GPU’s usage, memory, sensors, engine histories and, on NVIDIA, active processes |
| `d` / `n` | Open disk or network activity; ↑ / ↓ selects a device, `a` shows all |
| `f` in disk activity | Show filesystem capacity; ↑ / ↓ selects a mount |
| Esc or `b` | Go back (from capacity, return to disk activity) |
| `?` | Open or close the key guide; ↑ / ↓ scrolls, Esc returns to the current view |
| `q` | Go back one level, or quit from the overview |
| Ctrl-C | Quit from any view |

Graphs show newer data to the right. Press `h` to change the time span for
all graphs and process sparklines. Switching back to 60 seconds shows the
full retained minute immediately, without restarting collection.
CPU, GPU and RAM graphs use a fixed 0–100% scale and keep peaks when space
is tight. Missing readings leave a gap. A dot at the baseline marks a
measured zero or very low usage. On wide screens, framed panels separate the charts,
I/O, and process list. The CPU panel shows the selected window’s peak
when there’s room. The RAM panel shows current usage and total memory. On Linux,
`Avail` and `Cache` come from `MemAvailable` and `Cached`. On macOS,
`Free` excludes speculative pages, matching `vm_stat`, and `Cache` counts
file-backed pages. These figures overlap with other memory categories;
don’t add them together.

With room below RAM, stop plots swap usage and cached
memory. Swap is a percentage of allocated swap at each
sample, and cache is a percentage of physical RAM. Gaps mean no reading
or no allocated swap. Press `g` for larger graphs. On roomy terminals,
CPU and RAM share the top row, with swap and cache inside the RAM panel.
Logical CPUs and the busiest GPU share the bottom row. The GPU panel
shows overall usage and memory. Without a GPU, logical CPUs use the full width.
If all CPU histories won’t fit, a grid shows current loads instead.

Use `g`, `c`, `v`, `d`, or `n` to switch directly between monitoring views.
Repeat the current shortcut or press Esc to go back. If you opened a
resource from graphs, switching resources keeps graphs as the return view.
For example, `g` → `c` → `n` → Esc returns to graphs, not CPUs.
`Swap` shows how much swap is in use. Press `g` to see the allocated size too.
When swap is active and space permits, the RAM breakdown shows `In` and
`Out` in bytes per second. These rates come from Linux `pswpin`/`pswpout`
or macOS Mach swap counters, not changes in swap usage. A dash means
that direction lacks two comparable readings.
On Linux, the RAM breakdown adds `PSI10` when space and kernel support allow.
It’s the 10-second average percentage of time at least one task was stalled
waiting for memory, not the percentage of RAM in use.

The CPU strip shows current usage by logical CPU. A dot means idle and a
dash means unavailable. When there are more CPUs than bars, each bar shows
the busiest observed CPU in its group. With space to the right, `Max` shows
the busiest logical CPU’s **current** usage, not the window’s peak.
Press `c` for the history and current usage of each logical CPU.
History starts when the dashboard opens. Each CPU gets the same plot
height. On Linux and macOS, `User` includes nice time and `Sys` includes
interrupt time where reported. Both show shares of total CPU time between
two readings on `c` or `g`. They stay hidden until a valid interval is available.

When the Apple device registry or Linux hybrid CPU counters identify every
logical CPU as performance or efficiency, each group shows its mean usage
and clock speed when available. Core counts alone don’t determine membership.

The graph view and wide overview also show the host name, uptime, and
1-, 5-, and 15-minute load averages.

On Linux, `c` shows the firmware power profile when available. Otherwise
it shows the CPU energy performance preference (`EPP`) or, as a last resort,
the scaling governor. `mixed` means CPU policies differ. A `powersave`
governor alone doesn’t mean the desktop is in power saver mode.

The Linux CPU page also shows each logical CPU’s driver-reported frequency
(`scaling_cur_freq`) when there’s room. This can be the requested frequency
rather than a measured clock. Temperatures come from hardware monitors.
`Temp` shows the hottest reported Intel package or AMD die. Intel threads
on the same physical core share a temperature. A dash marks a missing
reading. When Linux lets your user read RAPL energy counters, `CPU packages`
shows average watts across packages since the previous sample. The first
sample, counter resets and unreadable packages leave that row hidden.

The `c` header shows the processor model and core layout when space allows.
`P` and `E` count performance and efficiency cores; `C` and `T` count
physical cores and hardware threads. Load averages cover 1, 5 and 15 minutes.

On macOS, `Temp` shows die temperature when available. `Thermal` warns
when the system’s thermal state rises above nominal. On Apple
silicon laptops that expose `SystemLoad` through the battery controller,
`System` shows whole-machine watts, not CPU package power or charger input.
On Apple silicon, `CPU` watts come from the separate IOReport CPU energy
counter, averaged over the sampling interval. On supported chips, stop also
samples performance and efficiency cluster clocks. These are averages over
active time in each performance state, not instantaneous per-core clocks.

`Bat` shows charge and status for the built-in battery (the first system
battery on Linux). These readings need no helper commands or elevation.
When space is tight, the CPU list takes priority.

Name filters match substrings without regard to case. `pid:` matches an
exact PID. `user:` matches an exact username or numeric UID. These filters
also work in tree view.

While the table is paused, graphs keep updating. You can still filter,
sort, and inspect the paused rows. Details follow the live process only
when stop can verify its identity. Press `p` again to jump to the latest
reading.

On Linux and macOS, sort by Read or Write to see disk bytes per second
for each process. Narrow tables replace RAM with the selected rate. Rates
use changes in OS disk counters between consecutive samples, not all bytes
passed to read and write calls. A dash means no baseline, a changed process
identity, a reset, or an unreadable counter. A measured zero shows as 0B.

The process table bolds the active sort column and inverts the selected
row, even with `NO_COLOR`. Wide tables show CPU history beside
each process’s current CPU percentage. Each sparkline scales to one core
or the process’s peak, whichever is higher. A dash means stop couldn’t
verify the process’s identity. On desktop, CPU values match the CPU chart.
RAM values use one consistent violet to distinguish them from process names.

CPU, GPU, and RAM graphs use brighter colors higher up and dim older
samples toward the left. Swap, cache, and I/O use one hue per trace.
stop uses smooth gradients on truecolor terminals, approximates them with
256 colors where available, and otherwise uses your terminal’s ANSI palette.
It leaves the background alone and uses native ANSI colors when
`COLORFGBG` reports a white background. Set `NO_COLOR=1` for monochrome.

The process tree uses parent relationships from the current snapshot.
Fold a branch with ← to see its combined CPU and RAM marked `Σ`. On wide
screens the process count replaces the CPU sparkline. Totals include the
parent and all observed descendants. A dash means a reading was missing;
summed RSS can count shared pages more than once. Enter still inspects the
parent. Sorting ranks siblings by their individual values so folding doesn’t
reorder them. Filtering keeps matching processes and their ancestors,
temporarily opening folded branches.

The overview shows current utilization and history for the
busiest GPU. The GPU chart sits between CPU and RAM. GPU memory gets its
own line when there's room. When height is tight, all three charts switch
to inline sparklines.

Press `v` to see each GPU separately, with more space for usage and VRAM
than for individual engines. On Linux, stop reads AMD and Intel
cards from DRM sysfs. AMD drivers can report utilization and VRAM. The
detail page also shows available temperatures, power readings, and clocks,
including Intel i915 and Xe core clocks. A clock speed isn’t a measure of
utilization: if the driver exposes no busy counter, usage stays unknown.

On Linux, NVML can report NVIDIA GPU
utilization, dedicated VRAM, memory I/O, and video encoder and decoder
utilization. While `g` or `v` is open, stop also asks NVML for power draw, enforced
power limit, GPU temperature, fan 0 speed (% of intended maximum), and
core and memory clocks. Unsupported sensors are omitted.

Below the graphs on `v`, NVIDIA process rows show VRAM and the latest streaming
multiprocessor utilization (`SM`) when available. Use ↑ / ↓ to scroll.
Rows require a current compute or graphics client and a verified process
birth ID in the host PID namespace. SM readings need two consecutive
samples of the same process while `v` is open. A dash means unknown,
not zero.

On Apple silicon, the I/O Registry can report device, renderer and tiler
utilization and the GPU’s use of shared system RAM. With a single GPU,
stop also shows average GPU watts between samples when Apple’s private
IOReport interface exposes GPU energy. GPU MHz averages active time only.
Clock readings require matching I/O Registry frequency tables and IOReport
states. The first sample sets a baseline. The page charts the
counters each driver exposes, not individual GPU cores. Missing device
readings show as a dash.

On M3 Max, stop reads the hottest available sensor in a verified set for
each of the CPU and GPU (°C). The GPU page shows this temperature for a
single GPU. CPU temperature is collected on the CPU page but not displayed.
These read-only AppleSMC keys are model-specific. Other chips and failed
reads leave temperatures unknown; `Thermal` is never converted to degrees.

Disk and network show bytes per second. Each pair of directions shares
a scale set by the higher of the two peaks in the selected window.
Each direction shows its own peak when it differs from the current rate
and there’s room. In the disk and network views, wide terminals show
both directions side by side. Device lists put the busiest rows first.
Selecting a disk or interface shows its name and history and keeps it
selected even if the order changes. Disk totals sum observed whole
devices, not volumes or partitions. Network totals sum non-loopback
interfaces; traffic through multiple layers, such as a VPN, can appear on
more than one interface. Unavailable rates show as a dash, not zero.

Use ↑ / ↓ on the disk or network page to select a device. When space
allows, the graphs also show:

- **Disk:** read/write operations per second (IOPS) and mean time per
  completed read/write in milliseconds. With no completions, latency is
  unknown. Linux also reports the percentage of time the disk was busy.
  macOS reports request times, which can overlap, but not busy time.
- **Network:** packets per second and cumulative errors and drops, each
  in RX/TX order, plus administrative state, MTU and reported speed in
  Mbps. An interface marked up need not have a working connection.

The overview shows space on `/` (on macOS, the writable `Data` volume
when present). Press `d`, then `f` to see local mounts, fullest first.
Free space is what an ordinary user can allocate. The used percentage
excludes reserved blocks.
APFS volumes can report shared container fullness, not just their own usage.
The dashboard checks local mounts every five seconds and never adds their
capacities together. Linux skips network, FUSE, and other non-storage
mounts; macOS uses cached mount statistics, which can lag.

System CPU is across all cores; process CPU can exceed 100%. A process’s
RAM is its resident set size (RSS): memory currently in physical RAM,
including shared pages that may also count toward other processes. The table
uses binary units (`M` means MiB); details show full units.
Process details show the selected process’s command line when readable.
For a verified process with room to spare, they also show recent CPU and
RAM sparklines from the same identity-correlated history.
The dashboard decodes and wraps arguments only for the selected process.
When identity cannot be verified, details show a single reading rather than
following its PID.

## Shell reports

Use an explicit command to print a report. Human-readable output is the
default; use `--json` for structured output or `--jsonl` for streaming samples.

```bash
stop top                              # system summary + top 10 by CPU
stop list --name postgres              # immediate process inventory
stop inspect 1431                      # identity, arguments, paths and resources
stop top --sort mem --limit 20          # rank by RSS, without a CPU warm-up
stop sample --name node --count 5       # five filtered reports as they arrive
```

### Inventory and ranking

```bash
stop list                             # PID order, no implicit row limit
stop list --pid 1431
stop list --name postgres --user nick
stop list --sort mem --limit 20
stop list --sort cpu --limit 10        # requests a CPU measurement
stop list --cpu=500ms --json           # PID order, with measured CPU
stop top                              # one-shot system summary and ranking
stop top --sort mem --name node
```

`list`, `top`, and `sample` share `--pid`, `--name`, `--user`, `--sort`, and
`--limit`. Filters combine with AND. Names use case-insensitive substring
search; owners match a username or raw UID. Sorting is deterministic, with
PID as the tie-breaker and unavailable measurements last. `list` and `sample`
accept `cpu`, `mem`, `pid`, or `name`; `top` accepts `cpu` or `mem`.

`top` defaults to CPU ranking and ten rows. `list` defaults to PID order and
all matching rows. Counts are measured before limiting: `matched` is the
number of collected matches, `returned` is the number emitted, and `truncated`
is true only when a limit removed rows.

### Inspect a process or port

```bash
stop inspect 1431
stop inspect postgres                 # exact name, case-insensitive
stop inspect --name 123               # a numeric process name, not PID 123
stop inspect 1431 --cpu
stop inspect --port 3000 --json
```

A canonical decimal positional target is a PID; other targets are exact
names. There is no substring fallback. Search with `stop list --name ...`,
then inspect a PID. Multiple exact matches return exit 3 with candidate
identities on stderr. Human details quote argument boundaries. Long argument
lists use indexed entries with indented continuation lines; values wrap without
losing text. JSON preserves the argument array. Arguments and paths can contain secrets—take care before
sharing an inspection report.

Port inspection reports visible TCP listeners and UDP bindings. Established
TCP connections are excluded. Ownership is joined by PID **and native birth
ID**, never PID alone. `visibility: "partial"`, `inaccessible_processes`, and
`unattributed_sockets` describe known attribution gaps. Even a complete report
is limited to the observed process/network scope; it is not proof that a port
is universally free. Linux socket discovery uses the caller's network namespace.
Port inspection is unsupported on other platforms.

### Process trees

```bash
stop tree                             # full observed forest
stop tree 1431                        # subtree rooted at this PID
stop tree --name postgres --json
```

Name resolution follows `inspect`. Every collected process appears once in
the full forest. Missing parents become roots; self-links, known later-born
parents, and cycles cannot hide nodes. These are observed parent relationships,
not a historical or atomic lineage record.

### Finite sampling

```bash
stop sample                           # five points, 1s period, top 10 by CPU
stop sample --pid 1431 --count 10 --interval 500ms
stop sample --user nick --sort mem --limit 5 --rate 2 --jsonl
stop sample --name node --count 3 --json
```

`--count` accepts 1–1000. `--interval` accepts durations with `ms`, `s`, `m`,
or `h` suffixes, from 200ms to 24h. `--rate` is an alternative in Hz, up to
5 Hz, and cannot be combined with `--interval`.

Sampling primes CPU once, waits for the first measurement, then follows a
monotonic start-to-start schedule. It waits for fresh counters and skips
elapsed slots when collection, rendering, or output backpressure overruns the
schedule; it never emits catch-up bursts. `skipped_intervals` counts skipped
slots before the current point. Requested periods are not timing guarantees:
use acquisition timestamps and `cpu_interval_ms` for actual observations.

`--pid` binds the first observed native identity, before other filters. A
replacement process cannot take over the sample. `target_status` distinguishes
`not_observed_yet`, `observed`, and `no_longer_observed`; an observed identity
may still fail an additional name/owner filter. If a PID is visible but its
native identity is unavailable, sampling it fails rather than binding weakly.
Name and owner queries are reevaluated at each point, including after exec.
Empty points are still emitted. A completed run exits 0 if any point matched,
or 2 if none did.

Human output and `--jsonl` stream each point immediately. `--json` retains
points and emits one final document with `requested_count`, `count`,
`completed`, `interrupted`, and `samples`. These flags describe collection,
before final JSON delivery; interrupting delivery can exit 130 even if
collection had already completed.

Handled Ctrl-C exits 130. With a responsive consumer, interruption during
collection leaves a valid incomplete JSON document or complete JSONL points.
If a pipe consumer stops reading, stop allows a short flush grace period,
then exits even if the current record or document is unfinished; earlier
complete JSONL records remain valid. Closing a pipe consumer stops sampling
successfully, including during long waits. Forced termination cannot guarantee
valid output.

## CPU and availability

Inventory, inspection, trees, port lookup, and memory ranking do not measure
CPU unless requested. `--cpu` adds a default 250ms measurement window;
`--cpu=500ms` chooses another window (200ms–24h). The equals sign is required
for an explicit duration. CPU sorting requests the default window automatically.
Sampling always measures CPU over its own cadence and rejects `--cpu`.

Process CPU is percent of **one core**, so it can exceed 100%. System CPU is
normalized across cores. A new process, unavailable counter, or invalid
baseline yields `null`, not a fabricated zero. Human reports omit unrequested
CPU columns and show `n/a` for unavailable values (`not supported` for fields
the platform does not provide). Memory columns use RSS and explicit binary
units such as MiB; JSON uses raw bytes.

Unavailable scalar facts are `null`. The sparse `unavailable` map explains
missing fields with `not_requested`, `missing_baseline`, `unknown`, or
`unsupported`. Inventory does not request command lines, executable paths,
working directories, thread counts, or cumulative I/O; `inspect` requests them.
An empty `cmdline` is explained in the same map. The backend cannot distinguish
some unreadable zero counters from real zero: ambiguous zero memory/I/O facts
and zero start timestamps are reported as unknown. Thread counts are currently
unsupported on macOS. Human output escapes terminal controls in process text;
`NO_COLOR` disables color, which is otherwise terminal-only.

Human reports use local time; process start times include the UTC offset.
Sample headings show the local date and time to the millisecond. Detailed
acquisition windows and CPU measurement intervals are available in JSON. Process tables
shorten names and usernames to fit the terminal, without shortening numbers.
A short notice identifies incomplete process data or an incomplete port
search. An empty report means nothing was found, not that a process or port
is guaranteed absent.

## JSON contract

All machine formats are explicit; piping does not change the format. `--pretty`
implies `--json`. `--jsonl` is available only for `sample`. Reports use
`schema_version: 1` (also on each sample point), snake_case keys, and additive
availability metadata. This schema version is independent of the crate version.

Collection metadata includes:

- `collection_started_at`, `collected_at`, `collection_duration_ms`: the
  acquisition window, not an atomic snapshot.
- `cpu_interval_ms`: the actual system CPU baseline interval, or `null` when
  CPU was not measured. Per-process deltas span the corresponding process reads.
- `scope_id`: an opaque boot/PID-numbering scope, or `null` if unavailable.
- `scope_pid`: a PID-scoped collection, or `null` for the visible inventory.
- `inaccessible_processes`: observed candidates with limited basic facts or
  lost during enrichment. It cannot count processes hidden from enumeration.

Process correlation requires **`scope_id` + `pid` + `birth_id`**. Birth IDs are
opaque native tokens, not timestamps. `start_time` is a human Unix-seconds
field, not a reuse-safe identity. If scope or birth ID is unavailable, do not
infer identity continuity across invocations.

Report shapes (metadata omitted here):

| Command | Payload |
|---|---|
| `list` | `total_processes`, `matched`, `returned`, `truncated`, `processes` |
| `top` | List payload plus system CPU and memory metrics |
| `inspect <target>` | `target`, `process` (object or `null`) |
| `tree` | `total_processes`, `roots` (nodes with `process` and `children`) |
| `inspect --port` | `port`, `visibility`, `inaccessible_processes`, `unattributed_sockets`, `owners` |
| `sample --json` | `started_at`, `interval_ms`, `requested_count`, `count`, `completed`, `interrupted`, `samples` |
| `sample --jsonl` | One self-contained point per line: index/count/period, skipped slots, collection metadata, list payload, system metrics, optional target status |

`total_processes` counts the visible inventory within the requested PID scope,
before query filtering; a full tree counts successfully collected nodes.
Port reports include `scope_id`, process acquisition metadata in
`process_collection`, and separate `scan_started_at`, `scanned_at`, and
`scan_duration_ms` fields. Each owner has `process` and `sockets`; socket
records contain `protocol`, `local_address`, `local_port`, and `state`.

Successful and empty reports go to stdout. Ambiguity, usage, and operational
errors go to stderr, as JSON when a machine format was selected. An empty
result means **no match observed**, not universal absence.

| Exit | Meaning |
|---|---|
| 0 | Success (or a consumer closed the output pipe) |
| 1 | Usage or operational error |
| 2 | No match observed |
| 3 | Ambiguous `inspect`/`tree` target; candidates reported |
| 130 | Handled interruption |

## Changes to bare stop

Bare `stop` opens the dashboard. Use `stop top`
for the previous one-shot report, or `stop top --json` for structured output.

## Upgrading from 0.0.x

0.1.0 changed the CLI and JSON contracts. Update scripts rather than treating
this as a presentation-only upgrade:

- Replace `--watch` with finite `sample --count N --interval 1s`. Use `--jsonl`
  for streaming output; there is no unbounded watch mode.
- Replace `--sort-by mem --top-n 5` with `top --sort mem --limit 5`.
- Replace name, user, and PID `--filter` expressions with explicit selectors
  on `list`, `top`, or `sample`. For numeric predicates, filter JSON with a
  tool such as `jq`. CSV output is no longer supported.
- Use `top` for a system summary and the top ten processes by CPU, or
  `list` for PID-ordered inventory without a CPU warm-up.
- Inspect/tree names resolve exactly; use `list --name` for substring search.
- Machine reports use the envelopes, nullable facts, native identity, timing,
  and exit codes documented above. `--pretty` selects JSON on its own, and
  empty results go to stdout with exit 2.

## Development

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

## License

MIT

## Screenshots

The same sample workload in two terminal sizes.

**Desktop (120×36)**

![CPU, GPU, RAM, disk and network charts beside the process list](https://raw.githubusercontent.com/nijaru/stop/main/docs/desktop.png)

**Portrait (45×37)**

<img src="https://raw.githubusercontent.com/nijaru/stop/main/docs/portrait.png" width="429" alt="CPU, GPU and RAM charts stacked above transfer rates and the process list">
