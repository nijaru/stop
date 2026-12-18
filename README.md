# stop

**stop** is a terminal system monitor for Linux and macOS. Watch CPU, RAM,
GPU, disk and network activity alongside the processes using those resources.

On a wide terminal, charts sit beside the process list. In a narrow SSH
session, they stack above it. Even at 24×9, you can see CPU and RAM history
and the busiest processes.

## Install

Run these commands on the machine you want to monitor (Rust 1.95 or newer):

```bash
cargo install stop-cli --locked
stop
```

## Dashboard

Run `stop` to open the dashboard. Press `?` for all shortcuts.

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
| `q` | Go back or quit |

## Shell reports

Use a subcommand for noninteractive output:

```bash
stop top                              # Top 10 processes by CPU
stop list --name postgres             # Find processes by name
stop inspect --port 3000 --json       # Identify the port owner
stop tree 1431                        # Show a process and its descendants
stop sample --name node --count 5     # Take five readings
```

## Documentation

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
