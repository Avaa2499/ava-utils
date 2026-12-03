use super::{Memory, invalid};
use std::io;

pub(super) fn cpu(text: &str) -> io::Result<f64> {
    let mut counts = text
        .lines()
        .map(str::split_ascii_whitespace)
        .find_map(|mut fields| (fields.next() == Some("cpu")).then_some(fields))
        .ok_or_else(|| invalid("missing aggregate CPU counters"))?;
    let mut total = 0_u64;
    let mut idle = 0_u64;
    // Guest time is already included in user and nice time.
    for index in 0..8 {
        let Some(field) = counts.next() else {
            if index < 4 {
                return Err(invalid("incomplete aggregate CPU counters"));
            }
            break;
        };
        let count = field
            .parse::<u64>()
            .map_err(|_| invalid("invalid CPU counter"))?;
        total = total
            .checked_add(count)
            .ok_or_else(|| invalid("CPU counter sum overflows"))?;
        if index == 3 || index == 4 {
            idle += count;
        }
    }
    if total == 0 {
        return Err(invalid("CPU counters have no elapsed time"));
    }
    Ok(100.0 * (total - idle) as f64 / total as f64)
}

pub(super) fn memory(text: &str) -> io::Result<Memory> {
    let bytes = |key| {
        let mut fields = text
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .ok_or_else(|| invalid("missing memory counter"))?
            .split_ascii_whitespace();
        let count = fields.next().and_then(|field| field.parse::<u64>().ok());
        if fields.next() != Some("kB") || fields.next().is_some() {
            return Err(invalid("invalid memory counter unit"));
        }
        count
            .and_then(|count| count.checked_mul(1024))
            .ok_or_else(|| invalid("invalid memory counter"))
    };
    let total_bytes = bytes("MemTotal:")?;
    let available_bytes = bytes("MemAvailable:")?;
    let used_bytes = total_bytes
        .checked_sub(available_bytes)
        .ok_or_else(|| invalid("available memory exceeds total memory"))?;
    Ok(Memory {
        total_bytes,
        used_bytes,
    })
}
