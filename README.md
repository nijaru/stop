# stop

**stop** is a terminal system monitor for Linux and macOS. It keeps resource
history and busy processes on the same screen, even when you SSH into a
server from your phone.

Run `stop` for a live dashboard, `stop top` for a snapshot, or
`stop inspect --port 3000` to find out what’s listening on a port.
Despite the name, stop doesn’t terminate processes.

## Install

Install `stop-cli` on the machine you want to monitor. You’ll need
[Rust](https://rustup.rs/) 1.95 or newer.

```bash
cargo install stop-cli --locked
stop
```

## Dashboard

On a wide terminal, CPU, RAM, GPU, disk and network charts sit beside the
process list. Each process has its own CPU sparkline so you can tell a
brief spike from sustained load. GPU metrics depend on hardware and driver
support.

In a narrow terminal, the charts stack above the list. Resize the window
or bring up your phone’s keyboard without losing your history, filter or
selection. Even at 24×9, you can still see CPU and RAM history and the
busiest processes.

If the list moves too fast, press `p` to pause it. The charts keep updating
while you filter with `/`, select a process and press Enter to inspect it.
Press `p` again to catch up.

| Key | Action |
|---|---|
| ↑ / ↓ or `k` / `j` | Select a process |
| Enter | Inspect the selected process |
| `/` | Filter by name, `pid:42` or `user:alice` |
| `s` / `r` | Change the sort column or reverse the order |
| `t` | Toggle the process tree |
| `g` | Expand graphs |
| `c` / `v` | Inspect CPU or GPU activity |
| `d` / `n` | Inspect disk or network activity |
| `?` | Show all shortcuts |
| `q` | Go back or quit |

## Shell reports

Subcommands print a report without opening the dashboard. Add `--json`
for structured output.

```bash
stop top                          # System summary and top 10 processes by CPU
stop top --sort mem --limit 5     # Five largest processes by resident memory
stop list --name postgres         # Find processes by part of their name
stop inspect --port 3000 --json   # Look up port ownership
stop tree 1431                    # Show a process and its descendants
```

To follow one process over time, use `sample`. This writes one JSON record
per reading to `samples.jsonl`, once a second for 30 readings:

```bash
stop sample --pid 1431 --count 30 --interval 1s --jsonl > samples.jsonl
```

If the process exits and the OS reuses its PID, stop won’t switch to the
new process. To follow all matching
processes, including new ones, use `--name` instead of `--pid`.

## Reference

- [Dashboard controls and metrics](https://github.com/nijaru/stop/blob/main/docs/dashboard.md)
- [Shell reports and JSON output](https://github.com/nijaru/stop/blob/main/docs/reports.md)
- [Upgrading existing scripts](https://github.com/nijaru/stop/blob/main/docs/upgrading.md)
- [Building and testing from source](https://github.com/nijaru/stop/blob/main/docs/development.md)

## License

MIT

## Screenshots

The same sample workload in two terminal sizes.

**Desktop (120×36)**

![CPU, GPU, RAM, disk and network charts beside the process list](https://raw.githubusercontent.com/nijaru/stop/main/docs/desktop.png)

**Portrait (45×37)**

<img src="https://raw.githubusercontent.com/nijaru/stop/main/docs/portrait.png" width="429" alt="CPU, GPU and RAM charts stacked above transfer rates and the process list">
