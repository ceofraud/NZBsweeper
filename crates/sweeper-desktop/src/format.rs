//! Human-readable sizes, speeds, durations and ages.

use chrono::{DateTime, Utc};

/// Binary units with the precision Finder uses: "512 bytes", "12 KB", "1.2 MB", "5.22 GB".
pub fn bytes(n: i64) -> String {
    let n = n.max(0) as f64;
    const K: f64 = 1024.0;
    if n < K {
        format!("{} bytes", n as i64)
    } else if n < K * K {
        format!("{:.0} KB", n / K)
    } else if n < K * K * K {
        format!("{:.1} MB", n / (K * K))
    } else if n < K * K * K * K {
        format!("{:.2} GB", n / (K * K * K))
    } else {
        format!("{:.2} TB", n / (K * K * K * K))
    }
}

/// "1.2/5.6 GB": both sizes in the unit of the total, for a download's progress.
pub fn size_pair(done: i64, total: i64) -> String {
    let total_text = bytes(total);
    let Some((_, unit)) = total_text.split_once(' ') else { return total_text };
    let divisor = match unit {
        "KB" => 1024f64,
        "MB" => 1024f64.powi(2),
        "GB" => 1024f64.powi(3),
        "TB" => 1024f64.powi(4),
        _ => return format!("{}/{total_text}", done.max(0)),
    };
    let decimals = match unit {
        "KB" => 0,
        "MB" => 1,
        _ => 2,
    };
    format!("{:.*}/{total_text}", decimals, done.clamp(0, total.max(0)) as f64 / divisor)
}

pub fn speed(bytes_per_second: i64) -> String {
    format!("{}/s", bytes(bytes_per_second))
}

/// "45s", "2m 10s", "1h 5m"; "–" when unknown.
pub fn duration(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "–".into();
    }
    let total = seconds.round() as i64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        if m > 0 { format!("{h}h {m}m") } else { format!("{h}h") }
    } else if m > 0 {
        if s > 0 { format!("{m}m {s}s") } else { format!("{m}m") }
    } else {
        format!("{s}s")
    }
}

/// "7 days, 19 hours (7 days)", "2 years, 11 months (1088 days)": the two largest units and the whole days,
/// as a post's age is shown (a year is 365 days, a month 30).
pub fn age(since: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = (now - since).num_seconds().max(0);
    format!("{} ({} days)", two_units(seconds), seconds / 86_400)
}

fn two_units(seconds: i64) -> String {
    const UNITS: [(i64, &str); 6] = [(31_536_000, "year"), (2_592_000, "month"), (86_400, "day"), (3_600, "hour"), (60, "minute"), (1, "second")];
    let unit = |n: i64, name: &str| if n == 1 { format!("1 {name}") } else { format!("{n} {name}s") };
    let Some(i) = UNITS.iter().position(|(size, _)| seconds >= *size).filter(|i| *i < UNITS.len() - 1) else {
        return unit(seconds, "second");
    };
    let (big, big_name) = UNITS[i];
    let (small, small_name) = UNITS[i + 1];
    format!("{}, {}", unit(seconds / big, big_name), unit(seconds % big / small, small_name))
}

/// The recovery blocks a PAR2 file holds, from its name: `x.vol03+04.par2` holds 4, the index none.
pub fn par2_blocks(name: &str) -> i64 {
    let lower = name.to_lowercase();
    let Some(stem) = lower.strip_suffix(".par2") else { return 0 };
    stem.rsplit_once('+').and_then(|(_, n)| n.parse().ok()).unwrap_or(0)
}

/// "1 file", "3 files".
pub fn files(n: usize) -> String {
    if n == 1 { "1 file".into() } else { format!("{n} files") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(bytes(0), "0 bytes");
        assert_eq!(bytes(12_345), "12 KB");
        assert_eq!(bytes(1_300_000), "1.2 MB");
        assert_eq!(bytes(5_600_000_000), "5.22 GB");
        assert_eq!(size_pair(1_300_000, 5_600_000_000), "0.00/5.22 GB");
        assert_eq!(size_pair(2_800_000_000, 5_600_000_000), "2.61/5.22 GB");
        assert_eq!(size_pair(0, 300), "0/300 bytes");
        assert_eq!(size_pair(10_000_000, 15_000_000), "9.5/14.3 MB");
        assert_eq!(duration(130.0), "2m 10s");
        assert_eq!(duration(3900.0), "1h 5m");
        assert_eq!(duration(f64::INFINITY), "–");
        let now = chrono::Utc::now();
        assert_eq!(age(now - chrono::Duration::hours(7 * 24 + 19) - chrono::Duration::minutes(3), now), "7 days, 19 hours (7 days)");
        assert_eq!(age(now - chrono::Duration::days(1088), now), "2 years, 11 months (1088 days)");
        assert_eq!(age(now - chrono::Duration::minutes(61), now), "1 hour, 1 minute (0 days)");
        assert_eq!(age(now - chrono::Duration::seconds(42), now), "42 seconds (0 days)");
        assert_eq!(par2_blocks("ct.Magazin.vol3+4.par2"), 4);
        assert_eq!(par2_blocks("Release.PAR2"), 0);
        assert_eq!(par2_blocks("movie.mkv"), 0);
    }
}
