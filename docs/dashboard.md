# Live dashboard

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

## Keyboard shortcuts

| Key | Action |
|---|---|
| ↑ / ↓ or `k` / `j` | Move through the process list |
| Page Up / Page Down | Move one visible page through the process list |
| `/` or `f` | Filter by name, `pid:42`, or `user:alice`; ↑ / ↓ moves through matches, Enter keeps the filter, Esc cancels |
| Esc (in the overview) | Clear the applied filter |
| `s` | Cycle CPU, RAM, PID, disk read, and disk write sorting |
| `r` | Reverse the current sort; unknown values stay last |
| `p` | Pause or resume the process table and its sparklines |
| `F` | Toggle following the highlighted process as its rank changes |
| `t` | Toggle the process tree; ← folds a branch or goes to its parent, → opens it or goes to its first child |
| Enter | Inspect the selected process, command, runtime, and thread count |
| ↑ / ↓ in process details | Inspect the previous or next process in the list |
| `j` / `k` in process details | Scroll down or up; Page Down / Page Up moves a page, Home / End jumps to the top or bottom |
| `h` | Cycle graph history: 60 seconds (default) → 15 → 30 → 60 |
| `g` | Expand CPU and RAM history; roomy terminals also show disk, network and the busiest GPU |
| `c` | Show logical CPU histories, usage, clocks, thermals, power and battery where available; ↑ / ↓ scrolls |
| `v` | Inspect each GPU’s usage, memory, sensors, engine histories and, on NVIDIA, active processes |
| `d` / `n` | Open disk or network activity; ↑ / ↓ selects a device, `a` shows all |
| `f` in disk activity | Browse filesystem capacity; ↑ / ↓ selects a mount. Roomy disk views also preview mounts beside device activity |
| Esc or `b` | Go back (from capacity, return to disk activity) |
| `?` | Open or close the key guide; ↑ / ↓ scrolls, Esc returns to the current view |
| `q` | Go back one level, or quit from the overview |
| Ctrl-C | Quit from any view |

## Graphs and history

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
CPU, RAM and the busiest GPU share the left column. Disk and network
histories use the same time window on the right. Press `c` for individual
CPU histories.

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

## CPU, power and battery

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
rather than a measured clock. When Linux lets your user read RAPL energy
counters, `CPU packages` shows average watts across packages since the previous
sample. The first sample, counter resets and unreadable packages leave that
row hidden.

The overview and `g` show CPU temperature beside utilization when space
allows. The CPU page (`c`) adds the detail the hardware can identify:

- **Intel Linux:** `Temp` is the hottest reported package. Threads on the
  same physical core share a reading. If the package and core IDs cannot
  be matched safely, stop omits those readings rather than guessing.
- **AMD Linux:** `Temp` is the hottest reported `Tdie`. If unavailable,
  `Tctl` is the fan-control value, which can include an offset. `CCD1`,
  `CCD2`, etc. identify chiplets, not cores. On systems with multiple
  AMD sensor devices, the hwmon number distinguishes their readings.
- **ARM Linux:** `Temp` is the highest reading from recognized CPU thermal
  zones. Board, GPU and general SoC temperatures aren't substituted.

The `c` header shows the processor model and core layout when space allows.
`P` and `E` count performance and efficiency cores; `C` and `T` count
physical cores and hardware threads. Load averages cover 1, 5 and 15 minutes.

On M3 Max, `Temp` is the average across the available probes for that
component, counting each sensor group once. The Performance and Efficiency
headings on `c` show separate averages for those groups. Their probes don't
map reliably to individual cores, so core rows omit temperatures.

On macOS, `Thermal` warns about serious or critical thermal pressure.
On Apple silicon, `System` shows the latest whole-machine power reading
from AppleSMC (`PSTR`) when available. It updates independently of the CPU
and GPU averages, so it can lag a sudden change in load. stop doesn't
substitute charger input or add up component estimates.
On Apple silicon, `CPU` watts come from the separate IOReport CPU energy
counter, averaged over the sampling interval. On supported chips, stop also
samples performance and efficiency cluster clocks. These are averages over
active time in each performance state, not instantaneous per-core clocks.

`Bat` shows charge and status for the built-in battery (the first system
battery on Linux). These readings need no helper commands or elevation.
When space is tight, the CPU list takes priority.

## Processes

Name filters match substrings without regard to case. `pid:` matches an
exact PID. `user:` matches an exact username or numeric UID. These filters
also work in tree view.

The highlight stays on the same row while the list sorts. Press `F` to
follow a process instead. The table heading shows **Follow** and the PID
when space allows, or **F** on narrow screens. Press `F` again or move to another row to stop. Following
requires a verified identity and ends if stop loses track of that process.
Use `p` to freeze the whole table before picking a row in a busy list.

When the PID column doesn't fit, the plain list can show the selected
PID and rank in its heading. Enter opens process details. On tall or wide
screens the list stays below the details; on short screens the command
takes priority. In tall portrait views the CPU and RAM histories stay
visible as you scroll the command. The table highlights only a verified
match. If the process exits or its identity becomes unavailable, the
highlight disappears. Use ↑ / ↓ to switch processes without closing
details. This respects filtering and the current list order. Use `j` / `k`
to scroll long commands and Esc to return to the list with the new selection.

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
row, even with `NO_COLOR`. Tables at least 36 columns wide show CPU history
beside each process’s current CPU percentage. Each sparkline scales to one core
or the process’s peak, whichever is higher. A dash means stop couldn’t
verify the process’s identity. Narrow tables keep color on the selection
and sort heading. In wider tables, CPU values match the CPU chart and
RAM values use a cool violet.

CPU, GPU, and RAM graphs shift hue and brighten as usage rises, and dim older
samples toward the left. Swap, cache, and I/O use brightness to show activity
while keeping the two traces in each pair distinct. Process sparklines use
the same shading as their graphs, relative to each sparkline’s own scale.
stop uses smooth gradients on truecolor terminals, approximates them with
256 colors where available, and otherwise uses your terminal’s ANSI palette.
The dashboard keeps your terminal background. A blue-gray highlight marks
the selected row and shortcut keys. On ANSI terminals and when `COLORFGBG`
reports a white background, selection uses native reverse video and RAM
uses the terminal’s blue. Set `NO_COLOR=1` for monochrome.

The process tree uses parent relationships from the current snapshot.
Fold a branch with ← to see its combined CPU and RAM marked `Σ`. Where
the CPU sparkline fits, the process count replaces it. Totals include the
parent and all observed descendants. A dash means a reading was missing;
summed RSS can count shared pages more than once. Enter still inspects the
parent. Sorting ranks siblings by their individual values so folding doesn’t
reorder them. Filtering keeps matching processes and their ancestors,
temporarily opening folded branches.

## GPU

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
utilization. The overview shows temperature and power draw when available.
While `g` or `v` is open, stop also asks NVML for the enforced power limit,
fan 0 speed (% of intended maximum), and core and memory clocks.
Unsupported sensors are omitted.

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

On M3 Max, stop reads model-specific AppleSMC sensors for the CPU and,
when there is a single GPU, the GPU. Other chips and failed reads leave
temperatures unknown. `Thermal` is never converted to degrees.

## Disk and network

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
Wider tables add total size, used bytes and a usage bar. Free space is what
an ordinary user can allocate. Size includes reserved blocks, so used and
free may not add up to size. The used percentage excludes reserved blocks.
APFS volumes can report shared container fullness, not just their own usage.
The dashboard checks local mounts every five seconds and never adds their
capacities together. Linux skips network, FUSE, and other non-storage
mounts; macOS uses cached mount statistics, which can lag.

## Process measurements

System CPU is across all cores; process CPU can exceed 100%. A process’s
RAM is its resident set size (RSS): memory currently in physical RAM,
including shared pages that may also count toward other processes. The table
uses binary units (`M` means MiB); details show full units.

Press Enter to see the selected process’s command line when readable. If
there’s room, details also show recent CPU and RAM sparklines. The dashboard
reads arguments only for the selected process.

When the process exits, the view keeps its last readings and history and
shows **Exited**. If stop temporarily loses track of the process, it shows
**Unavailable** and resumes updates only if it can verify the same process.
If stop can’t verify the process when you open details, it shows a single
reading marked **Identity unverified**. It never follows a new process
that reuses the PID.
