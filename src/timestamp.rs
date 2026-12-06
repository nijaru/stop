//! UTC wall-clock timestamps for report metadata. Durations use monotonic clocks.

use jiff::Timestamp;

pub(crate) fn now_utc() -> String {
    format_utc(Timestamp::now())
}

fn format_utc(time: Timestamp) -> String {
    // Keep the published +00:00 suffix and 0/3/6/9-digit fractional precision.
    let format = match time.subsec_nanosecond() {
        0 => "%FT%T+00:00",
        n if n % 1_000_000 == 0 => "%FT%T%.3f+00:00",
        n if n % 1_000 == 0 => "%FT%T%.6f+00:00",
        _ => "%FT%T%.9f+00:00",
    };
    time.strftime(format).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_report_timestamps_preserve_offset_and_fractional_precision() {
        for (nanos, expected) in [
            (0, "2023-11-14T22:13:20+00:00"),
            (10_000_000, "2023-11-14T22:13:20.010+00:00"),
            (10_200_000, "2023-11-14T22:13:20.010200+00:00"),
            (10_200_300, "2023-11-14T22:13:20.010200300+00:00"),
        ] {
            let time = Timestamp::new(1_700_000_000, nanos).unwrap();
            let report_time = format_utc(time);
            assert_eq!(report_time, expected);
            assert_eq!(report_time.parse::<Timestamp>().unwrap(), time);
        }
    }
}
