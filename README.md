# stop

`stop` is a terminal system monitor for Linux and macOS. It’s designed for
small terminals, including SSH sessions on a phone.

Here’s the dashboard at 24 columns by 9 rows:

![At 24×9, stop shows CPU, GPU and memory usage above two processes sorted by CPU](https://raw.githubusercontent.com/nijaru/stop/main/docs/compact.png)

## Install

On the machine you want to monitor, install `stop` with [Rust](https://rustup.rs/)
1.95 or later:

```sh
cargo install stop-cli --locked
```

Run `stop` to open the dashboard or `stop top` to print a snapshot and exit.

## Dashboard

In a narrow terminal, the graphs stack above the process list. If you
resize the terminal, `stop` preserves the graph history, your filter and
the selected process.

<img src="https://raw.githubusercontent.com/nijaru/stop/main/docs/portrait.png" width="429" alt="Portrait terminal with CPU, GPU and memory graphs above disk and network rates and the process list">

In a wide terminal, the graphs move to the left. Each process has its own
CPU graph. You can compare it with the system graph to see which processes
were active during a spike.

![Desktop terminal with system graphs on the left and per-process CPU graphs on the right](https://raw.githubusercontent.com/nijaru/stop/main/docs/desktop.png)

Press `p` to pause the process list while you inspect a process. The
system graphs continue to update. Press `p` again to resume.

| Key | Action |
| --- | --- |
| ↑ / ↓ or `k` / `j` | Select a process |
| Enter | Inspect the selected process |
| `/` | Filter by name, `pid:42` or `user:alice` |
| `s` / `r` | Change the sort column or reverse the order |
| `p` | Pause or resume the process list |
| `t` | Toggle the process tree |
| `h` | Switch between 15, 30 and 60 seconds of history |
| `g` | Expand the graphs |
| `c` / `v` | Inspect CPU or GPU activity |
| `d` / `n` | Inspect disk or network activity |
| `?` | Show all shortcuts |
| `q` | Go back or quit from the dashboard |

## Shell commands

`stop top` prints a system summary and the ten processes using the most
CPU. To rank processes by resident memory instead, use `--sort mem`.

```sh
stop top
stop top --sort mem --limit 5
```

Use `list` to search by part of a process name. With a PID, you can
inspect a process or list its descendants.

```sh
stop list --name postgres
stop inspect 1431
stop tree 1431
```

You can also look up a process by port. Add `--json` to any of these
commands to get the report as JSON.

```sh
stop inspect --port 3000 --json
```

To record 30 samples of a process at one-second intervals, use `sample`
with `--jsonl`. Each line of the file contains one sample.

```sh
stop sample --pid 1431 --count 30 --interval 1s --jsonl > samples.jsonl
```

If the process exits, `--pid` won’t track another process that reuses
its PID. Use `--name` instead to include new matches as they start.

## Documentation

- [Dashboard controls and metrics](https://github.com/nijaru/stop/blob/main/docs/dashboard.md)
- [Shell reports and JSON output](https://github.com/nijaru/stop/blob/main/docs/reports.md)
- [Upgrading existing scripts](https://github.com/nijaru/stop/blob/main/docs/upgrading.md)
- [Building and testing from source](https://github.com/nijaru/stop/blob/main/docs/development.md)

## License

[MIT](https://github.com/nijaru/stop/blob/main/LICENSE)
