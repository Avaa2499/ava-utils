use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io;

const METHODS: [&str; 8] = ["pipe", "unix", "tcp", "inbox", "log", "shm", "mq", "broker"];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = env::args_os()
        .nth(1)
        .ok_or("usage: ipc-summary <results.csv>")?;
    let csv = fs::read_to_string(path)?;
    let mut sizes = BTreeMap::<u64, BTreeMap<&str, Vec<u64>>>::new();
    // ipc writes unquoted method,size,run,nanoseconds rows with no header.
    for (index, line) in csv.lines().enumerate() {
        let row: Vec<_> = line.split(',').collect();
        let [method, size, run, ns] = row.as_slice() else {
            return Err(bad_row(index).into());
        };
        let (Ok(size), Ok(_), Ok(ns)) = (size.parse(), run.parse::<u64>(), ns.parse()) else {
            return Err(bad_row(index).into());
        };
        if !METHODS.contains(method) {
            return Err(bad_row(index).into());
        }
        sizes
            .entry(size)
            .or_default()
            .entry(method)
            .or_default()
            .push(ns);
    }

    for (size, mut methods) in sizes {
        println!("\n## {}", size_label(size));
        println!("| method | runs | median | mean | 99th pct | min | max | speed (median) |");
        println!("|---|---|---|---|---|---|---|---|");
        for method in METHODS {
            if let Some(samples) = methods.get_mut(method) {
                samples.sort_unstable();
                print_row(method, size, samples);
            }
        }
    }
    Ok(())
}

fn bad_row(index: usize) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("invalid IPC CSV row {}", index + 1),
    )
}

fn size_label(size: u64) -> String {
    match size {
        1_024 => "1 KB".into(),
        1_048_576 => "1 MB".into(),
        524_288_000 => "500 MB".into(),
        1_073_741_824 => "1 GB".into(),
        _ if size >= 1024 && size.is_multiple_of(1024) => format!("{} KiB", size / 1024),
        _ => format!("{size} B"),
    }
}

fn micros(ns: u64) -> f64 {
    ns as f64 / 1_000.0
}

fn time(us: f64) -> String {
    if us < 1_000.0 {
        format!("{us:.1} µs")
    } else if us < 1_000_000.0 {
        format!("{:.2} ms", us / 1_000.0)
    } else {
        format!("{:.2} s", us / 1_000_000.0)
    }
}

fn p99_index(runs: usize) -> usize {
    // Nearest rank: ceil(0.99 * runs) - 1 for a zero-based index.
    runs - runs / 100 - 1
}

fn print_row(method: &str, size: u64, samples: &[u64]) {
    let runs = samples.len();
    let median = (micros(samples[(runs - 1) / 2]) + micros(samples[runs / 2])) / 2.0;
    let total: u128 = samples.iter().map(|&ns| u128::from(ns)).sum();
    let mean = total as f64 / runs as f64 / 1_000.0;
    let speed = size as f64 / (median / 1_000_000.0) / 1_000_000_000.0;
    println!(
        "| {method} | {runs} | {} | {} | {} | {} | {} | {speed:.2} GB/s |",
        time(median),
        time(mean),
        time(micros(samples[p99_index(runs)])),
        time(micros(samples[0])),
        time(micros(samples[runs - 1])),
    );
}

#[cfg(test)]
mod tests {
    use super::p99_index;

    #[test]
    fn uses_nearest_rank() {
        assert_eq!(p99_index(1), 0);
        assert_eq!(p99_index(100), 98);
        assert_eq!(p99_index(1_000), 989);
    }
}
