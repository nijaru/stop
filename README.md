# stop

`stop` is a terminal system monitor for Linux and macOS. The dashboard
shows CPU, memory, GPU, disk and network activity. Each process has its
own CPU history graph.

![System graphs and a process list with CPU history for each process](https://raw.githubusercontent.com/nijaru/stop/main/docs/desktop.png)

## Installation

Requires [Rust](https://rustup.rs/) 1.95 or later.

```sh
cargo install stop-cli --locked
```

## Dashboard

Run `stop` to open the dashboard. The graphs show the last minute by
default. Press `h` to switch between 15, 30 and 60 seconds. The system
and process graphs use the same time scale, so you can compare a CPU
spike with the activity of individual processes.

Press `/` to filter by process name, or enter `user:alice` or `pid:1431`
to narrow the list by owner or PID. Press Enter to apply the filter.
Use the arrow keys to select a process, then press Enter to inspect it.

If the list keeps changing order, press `p` to pause it. The system
graphs continue to update. Press `?` for all shortcuts or `q` to go back
or quit.

## Shell commands

`stop list --name` matches part of a process name. `stop inspect` takes
an exact name or PID. If several processes share a name, use `list` to
find the PID first.

```sh
stop top                         # System summary and top 10 processes by CPU
stop top --sort mem --limit 5    # Top 5 by resident memory
stop list --name postgres        # Processes with "postgres" in the name
stop inspect --port 3000         # Find the process listening on port 3000
stop tree 1431                   # PID 1431 and its descendants
```

Add `--json` to any of these commands for JSON output. To sample PID 1431
once a second for 30 readings and write one JSON object per line:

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
