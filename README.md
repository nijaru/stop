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

## Usage

Run `stop` to open the dashboard. Press `/` to filter the process list,
Enter to inspect a process, `?` for shortcuts or `q` to quit.

To print a report instead:

```sh
stop top                         # System summary and top 10 processes by CPU
stop top --sort mem --limit 5    # Top 5 by resident memory
stop list --name postgres        # Processes with "postgres" in the name
stop inspect --port 3000         # Find the process listening on port 3000
stop tree 1431                   # PID 1431 and its descendants
```

Add `--json` to any of these commands for JSON output. To record a series
of samples, use `stop sample` with `--jsonl`:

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
