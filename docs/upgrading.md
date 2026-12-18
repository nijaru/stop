# Upgrading stop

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
  and exit codes in the [report reference](reports.md). `--pretty` selects JSON on its own, and
  empty results go to stdout with exit 2.
