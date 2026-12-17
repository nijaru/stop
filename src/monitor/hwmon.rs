use std::{fs, io::ErrorKind, path::Path};

/// A driver may return a plausible input even when the sensor has failed.
/// The hwmon ABI makes the fault attribute optional, not the check if present.
pub(super) fn temperature_milli(dir: &Path, channel: &str) -> Option<i32> {
    let input = fs::read_to_string(dir.join(format!("{channel}_input"))).ok()?;
    match fs::read_to_string(dir.join(format!("{channel}_fault"))) {
        Ok(flag) if flag.trim() == "0" => (),
        Err(err) if err.kind() == ErrorKind::NotFound => (),
        _ => return None,
    }
    input.trim().parse().ok()
}
