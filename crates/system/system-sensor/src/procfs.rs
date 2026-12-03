use super::{Memory, invalid};
use std::collections::BTreeMap;
use std::io;

pub(super) struct CpuSnapshot {
    aggregate: CpuCounters,
    cores: BTreeMap<u32, CpuCounters>,
}

struct CpuCounters {
    total: u64,
    idle: u64,
}

pub(super) fn cpu(text: &str) -> io::Result<CpuSnapshot> {
    let mut aggregate = None;
    let mut cores = BTreeMap::new();
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        match fields.next() {
            Some("cpu") => aggregate = Some(cpu_counters(fields)?),
            Some(name) => {
                if let Some(core) = name.strip_prefix("cpu").and_then(|id| id.parse().ok()) {
                    cores.insert(core, cpu_counters(fields)?);
                }
            }
            None => {}
        }
    }
    Ok(CpuSnapshot {
        aggregate: aggregate.ok_or_else(|| invalid("missing aggregate CPU counters"))?,
        cores,
    })
}

fn cpu_counters<'a>(mut counts: impl Iterator<Item = &'a str>) -> io::Result<CpuCounters> {
    let mut total = 0_u64;
    let mut idle = 0_u64;
    // Guest time is already included in user and nice time.
    for index in 0..8 {
        let Some(field) = counts.next() else {
            if index < 4 {
                return Err(invalid("incomplete CPU counters"));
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
    Ok(CpuCounters { total, idle })
}

impl CpuCounters {
    fn use_since(&self, before: &Self) -> Option<f64> {
        let total = self.total.checked_sub(before.total)?;
        let idle = self.idle.checked_sub(before.idle)?;
        let busy = total.checked_sub(idle)?;
        (total != 0).then(|| 100.0 * busy as f64 / total as f64)
    }
}

impl CpuSnapshot {
    pub(super) fn use_since(&self, before: &Self) -> (Option<f64>, BTreeMap<u32, f64>) {
        let aggregate = self.aggregate.use_since(&before.aggregate);
        let cores = self
            .cores
            .iter()
            .filter_map(|(id, after)| Some((*id, after.use_since(before.cores.get(id)?)?)))
            .collect();
        (aggregate, cores)
    }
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
