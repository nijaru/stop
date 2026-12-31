# stop

`stop` (structured top) is a terminal system monitor for Linux and macOS.
Run `stop` to open the interactive dashboard. For a one-time report, run
`stop top` in the terminal or `stop top --json` in a script.

![System graphs and a process list with CPU history for each process](https://raw.githubusercontent.com/nijaru/stop/main/docs/desktop.png)

## Installation

Install a prebuilt binary with Homebrew on macOS or Linux:

```sh
brew install nijaru/tap/stop
```

Or build from source with [Rust](https://rustup.rs/) 1.95 or later:

```sh
cargo install stop-cli --locked
```

## Dashboard

The dashboard shows CPU, memory, GPU, disk and network activity. Each
process has its own CPU graph on the same time scale as the system graph.
By default, both show the last minute.

You can filter processes by name, owner or PID, browse the process tree,
and inspect a process’s full command and resource usage. Separate views
show activity by CPU core, GPU, disk and network interface.

On M3 Max, CPU and GPU temperatures are averages of the available sensors
for each component. The CPU (`c`) and GPU (`v`) views also show the hottest
sensor in the current sample, not a peak over time.

In narrow terminals, the graphs move above the process list. Resizing
preserves the graph history, filter and selection.

Press `/` to filter and `Enter` to apply. Press `Enter` again to inspect
the selected process. In either view, `/` edits the filter and `Backspace`
erases one character at a time. The inspector stays on the same process.
`Esc` cancels an edit, closes the inspector or clears the filter from the
process list.

Press `?` for keyboard shortcuts or `q` to quit from the dashboard.

## Shell commands

The subcommands run without an interactive terminal. They print text by
default and accept `--json` for use in scripts.

```sh
stop top                         # System summary and top 10 processes by CPU
stop top --sort mem --limit 5    # Top 5 by resident memory
stop list --name postgres        # Processes with "postgres" in the name
stop inspect --port 3000         # Find the process listening on port 3000
stop tree 1431                   # PID 1431 and its descendants
```

`stop sample` records a series of readings. This example samples PID 1431
once a second for 30 readings and writes one JSON object per line:

```sh
stop sample --pid 1431 --count 30 --interval 1s --jsonl > samples.jsonl
```

## Documentation

- [Dashboard controls and metrics](https://github.com/nijaru/stop/blob/main/docs/dashboard.md)
- [Shell reports and JSON output](https://github.com/nijaru/stop/blob/main/docs/reports.md)
- [Upgrading existing scripts](https://github.com/nijaru/stop/blob/main/docs/upgrading.md)
- [Building and testing from source](https://github.com/nijaru/stop/blob/main/docs/development.md)

## License

[MIT](https://github.com/nijaru/stop/blob/main/LICENSE)
