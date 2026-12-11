use std::fs;
use std::io;

/// Read the current `MemTotal` from `/proc/meminfo` in KiB.
pub fn read_mem_total_kb() -> io::Result<u64> {
    let content = fs::read_to_string("/proc/meminfo")?;
    parse_mem_total_kb(&content)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "MemTotal not found"))
}

/// Parse `MemTotal` (in KiB) from `/proc/meminfo` text.
pub fn parse_mem_total_kb(content: &str) -> Option<u64> {
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let num_str = rest.split_whitespace().next()?;
            return num_str.parse::<u64>().ok();
        }
    }
    None
}

/// Format KiB as a human-friendly GiB string, e.g. `15.4 GiB` or `47.4 GiB`.
pub fn format_kb_as_gib(kb: u64) -> String {
    let gib = kb as f64 / (1024.0 * 1024.0);
    format!("{gib:.1} GiB")
}

/// Return a modified `/proc/meminfo` string where `MemTotal`, `MemFree`, and `MemAvailable`
/// are each increased by `add_gb` GiB (`add_gb * 1024 * 1024` KiB).
pub fn spoof_meminfo(original: &str, add_gb: u64) -> String {
    let add_kb = add_gb.saturating_mul(1024 * 1024);
    let mut out = String::with_capacity(original.len() + 64);

    for line in original.lines() {
        if let Some(rewritten) = add_kb_to_field(line, "MemTotal:", add_kb)
            .or_else(|| add_kb_to_field(line, "MemFree:", add_kb))
            .or_else(|| add_kb_to_field(line, "MemAvailable:", add_kb))
        {
            out.push_str(&rewritten);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }

    out
}

fn add_kb_to_field(line: &str, prefix: &str, add_kb: u64) -> Option<String> {
    let rest = line.strip_prefix(prefix)?;
    let mut parts = rest.split_whitespace();
    let val: u64 = parts.next()?.parse().ok()?;
    let unit = parts.next().unwrap_or("kB");
    let new_val = val.saturating_add(add_kb);
    // Standard /proc/meminfo aligns values right-justified to column 24 (e.g. `MemTotal:       16384000 kB`)
    let width = 24usize.saturating_sub(prefix.len());
    Some(format!("{prefix}{new_val:>width$} {unit}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
MemTotal:       16384000 kB
MemFree:         2000000 kB
MemAvailable:    8000000 kB
Buffers:          500000 kB
Cached:          4000000 kB
";

    #[test]
    fn test_parse_mem_total_kb() {
        assert_eq!(parse_mem_total_kb(SAMPLE), Some(16_384_000));
    }

    #[test]
    fn test_spoof_meminfo_adds_exact_kb() {
        let spoofed = spoof_meminfo(SAMPLE, 32);
        let add_kb = 32 * 1024 * 1024;
        assert_eq!(parse_mem_total_kb(&spoofed), Some(16_384_000 + add_kb));
        assert!(spoofed.contains(&format!("{} kB", 2_000_000 + add_kb)));
        assert!(spoofed.contains(&format!("{} kB", 8_000_000 + add_kb)));
        assert!(spoofed.contains("Buffers:          500000 kB"));
        assert!(spoofed.contains("Cached:          4000000 kB"));
    }
}
