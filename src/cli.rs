//! Command-line requests. Collection policy is independent of output format.

use std::time::Duration;

use usage_rs::{Args, Subcommands};

use crate::model::SortKey;

pub const DEFAULT_CPU_WINDOW: Duration = Duration::from_millis(250);

#[derive(usage_rs::Cli, Debug)]
#[usage(
    name = "stop",
    bin = "stop",
    args_override_self = false,
    version,
    about = "Monitor CPU, memory, and processes in your terminal",
    after_help = "Run without arguments to open the live dashboard; press q to quit.\n\
    Use stop top for a one-shot report. Process CPU uses one core as 100%; system CPU uses all cores as 100%."
)]
pub struct Cli {
    #[usage(subcommand)]
    pub command: Option<Command>,
    #[usage(flatten)]
    pub output: OutputArgs,
    #[usage(flatten)]
    pub collection: CollectionArgs,
}

#[derive(Subcommands, Debug)]
pub enum Command {
    /// List processes (default order: PID).
    List(QueryArgs),
    /// Show details for a process or port.
    Inspect(InspectArgs),
    /// Show system usage and top processes (default: top 10 by CPU).
    Top(TopArgs),
    /// Show a process tree.
    Tree(TreeArgs),
    /// Sample process usage (default: 5 reports, 1 second apart).
    Sample(SampleArgs),
}

#[derive(Args, Debug, Default)]
pub struct OutputArgs {
    /// Output JSON.
    #[usage(long, global, display_order = 90)]
    pub json: bool,
    /// Pretty-print JSON (implies --json).
    #[usage(long, global, display_order = 91)]
    pub pretty: bool,
    /// Output one JSON object per sample.
    #[usage(long, global, display_order = 92)]
    pub jsonl: bool,
}

impl OutputArgs {
    pub fn document(&self) -> bool {
        self.json || self.pretty
    }
}

#[derive(Args, Debug, Default)]
pub struct CollectionArgs {
    /// Measure CPU (default: 250ms; use --cpu=500ms to change).
    #[usage(
        long,
        global,
        display_order = 80,
        require_equals,
        default_missing = "250ms",
        value_name = "DURATION"
    )]
    pub cpu: Option<CpuWindow>,
}

impl CollectionArgs {
    pub fn window(&self, sort: SortKey) -> Option<Duration> {
        self.cpu
            .map(|window| window.0)
            .or_else(|| (sort == SortKey::Cpu).then_some(DEFAULT_CPU_WINDOW))
    }
}

#[derive(Args, Debug, Default)]
#[usage(args_override_self = false)]
pub struct Filters {
    /// Filter by process ID.
    #[usage(long)]
    pub pid: Option<std::num::NonZeroU32>,
    /// Filter by part of a process name (case-insensitive).
    #[usage(short, long)]
    pub name: Option<String>,
    /// Filter by username or UID.
    #[usage(short, long)]
    pub user: Option<String>,
    /// Show at most N processes.
    #[usage(short, long, value_name = "N")]
    pub limit: Option<std::num::NonZeroUsize>,
}

#[derive(Args, Debug)]
#[usage(args_override_self = false)]
pub struct QueryArgs {
    #[usage(flatten)]
    pub filters: Filters,
    /// Sort by CPU, memory (RSS), PID, or name.
    #[usage(short, long, value_enum)]
    pub sort: Option<SortKey>,
}

#[derive(Args, Debug)]
#[usage(args_override_self = false)]
pub struct TopArgs {
    #[usage(flatten)]
    pub filters: Filters,
    /// Sort by CPU or memory (RSS).
    #[usage(short, long, value_enum)]
    pub sort: Option<TopSort>,
}

#[derive(usage_rs::ValueEnum, Clone, Copy, Debug)]
pub enum TopSort {
    Cpu,
    Mem,
}

impl From<TopSort> for SortKey {
    fn from(sort: TopSort) -> Self {
        match sort {
            TopSort::Cpu => Self::Cpu,
            TopSort::Mem => Self::Mem,
        }
    }
}

#[derive(Args, Debug)]
#[usage(args_override_self = false)]
pub struct InspectArgs {
    /// Process ID or exact name (case-insensitive).
    pub target: Option<String>,
    /// Select by exact name, even if the name is a number.
    #[usage(long)]
    pub name: Option<String>,
    /// Find processes listening on a TCP port or bound to a UDP port.
    #[usage(long)]
    pub port: Option<std::num::NonZeroU16>,
}

#[derive(Args, Debug)]
#[usage(args_override_self = false)]
pub struct TreeArgs {
    /// Root process ID or exact name (default: all processes).
    pub target: Option<String>,
    /// Select the root by exact name, even if the name is a number.
    #[usage(long)]
    pub name: Option<String>,
}

#[derive(Args, Debug)]
#[usage(args_override_self = false)]
pub struct SampleArgs {
    #[usage(flatten)]
    pub query: QueryArgs,
    /// Number of reports (1-1000).
    #[usage(long, default = "5")]
    pub count: SampleCount,
    /// Time between samples (200ms-24h; default: 1s).
    #[usage(long, value_name = "DURATION")]
    pub interval: Option<CpuWindow>,
    /// Samples per second, instead of --interval (maximum: 5).
    #[usage(long, value_name = "HZ", conflicts("--interval"))]
    pub rate: Option<f64>,
}

impl SampleArgs {
    pub fn period(&self) -> Duration {
        self.interval
            .map(|window| window.0)
            .or_else(|| self.rate.map(|r| Duration::from_secs_f64(1.0 / r)))
            .unwrap_or(Duration::from_secs(1))
    }
}

impl Cli {
    pub fn validate(&self) -> Result<(), String> {
        match &self.command {
            Some(Command::Inspect(args)) => {
                let selectors = [
                    args.target.is_some(),
                    args.name.is_some(),
                    args.port.is_some(),
                ];
                if selectors.into_iter().filter(|given| *given).count() != 1 {
                    return Err("inspect requires exactly one of TARGET, --name or --port".into());
                }
            }
            Some(Command::Tree(args)) if args.target.is_some() && args.name.is_some() => {
                return Err("tree accepts either TARGET or --name".into());
            }
            Some(Command::Sample(args)) => {
                if let Some(rate) = args.rate {
                    validate_sample_rate(rate)?;
                }
            }
            _ => {}
        }
        if self.output.jsonl && self.output.document() {
            return Err("--jsonl cannot be combined with --json or --pretty".into());
        }
        if self.output.jsonl && !matches!(self.command, Some(Command::Sample(_))) {
            return Err("--jsonl is only supported by sample".into());
        }
        if self.command.is_none() && (self.output.document() || self.collection.cpu.is_some()) {
            return Err("report options need a command; try stop top --help".into());
        }
        if matches!(self.command, Some(Command::Sample(_))) && self.collection.cpu.is_some() {
            return Err("sample measures CPU automatically; remove --cpu".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SampleCount(pub usize);

impl std::str::FromStr for SampleCount {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, String> {
        value
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=1000).contains(n))
            .map(Self)
            .ok_or_else(|| "count must be between 1 and 1000".into())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CpuWindow(pub Duration);

impl std::str::FromStr for CpuWindow {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, String> {
        let (number, multiplier) = if let Some(v) = value.strip_suffix("ms") {
            (v, 0.001)
        } else if let Some(v) = value.strip_suffix('s') {
            (v, 1.0)
        } else if let Some(v) = value.strip_suffix('m') {
            (v, 60.0)
        } else if let Some(v) = value.strip_suffix('h') {
            (v, 3600.0)
        } else {
            return Err("duration must use ms, s, m, or h".into());
        };
        let seconds = number.parse::<f64>().map_err(|_| "invalid duration")? * multiplier;
        if !seconds.is_finite()
            || seconds < sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.as_secs_f64()
            || seconds > 86400.0
        {
            return Err("duration must be between 200ms and 24h".into());
        }
        Ok(Self(Duration::from_secs_f64(seconds)))
    }
}

fn validate_sample_rate(rate: f64) -> Result<(), String> {
    if !rate.is_finite()
        || rate < 1.0 / 86400.0
        || rate > 1.0 / sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.as_secs_f64()
    {
        return Err("rate must be between one sample per 24h and 5 samples per second".into());
    }
    Ok(())
}

pub fn parse_pid(target: &str) -> Option<u32> {
    if target.is_empty()
        || !target.bytes().all(|c| c.is_ascii_digit())
        || (target.len() > 1 && target.starts_with('0'))
    {
        return None;
    }
    target.parse().ok()
}
