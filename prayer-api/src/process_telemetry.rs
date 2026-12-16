//! Host-process telemetry for the Prayer API binary.

use std::fs;
use std::time::Duration;

const DEFAULT_INTERVAL_SECS: u64 = 30;
const DEFAULT_WARN_RSS_MB: u64 = 8 * 1024;

/// Start periodic process telemetry unless disabled with `PRAYER_TELEMETRY=0`.
pub fn start_process_telemetry(process_name: &'static str) {
    if std::env::var("PRAYER_TELEMETRY")
        .is_ok_and(|v| matches!(v.trim(), "0" | "false" | "FALSE" | "off" | "OFF"))
    {
        tracing::info!(process = process_name, "process telemetry disabled");
        return;
    }

    let interval = env_u64("PRAYER_TELEMETRY_INTERVAL_SECS").filter(|&v| v > 0).unwrap_or(DEFAULT_INTERVAL_SECS);
    let warn_rss_mb = env_u64("PRAYER_TELEMETRY_WARN_RSS_MB").unwrap_or(DEFAULT_WARN_RSS_MB);
    tracing::info!(process = process_name, interval_secs = interval, warn_rss_mb, "process telemetry enabled");

    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(interval));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            match ProcessSnapshot::capture() {
                Ok(s) => {
                    macro_rules! emit {
                        ($lvl:ident, $msg:literal) => {
                            tracing::$lvl!(
                                process = process_name, pid = s.pid, rss_mb = s.rss_mb,
                                vm_size_mb = s.vm_size_mb, peak_rss_mb = s.peak_rss_mb,
                                peak_vm_size_mb = s.peak_vm_size_mb, rss_anon_mb = s.rss_anon_mb,
                                vm_data_mb = s.vm_data_mb, anon_maps = s.anon_maps,
                                anon_rss_mb = s.anon_rss_mb, anon_128m_maps = s.anon_128m_maps,
                                threads = s.threads, fd_count = s.fd_count, $msg
                            );
                        };
                    }
                    if s.rss_mb >= warn_rss_mb {
                        emit!(warn, "process memory above warning threshold");
                    } else {
                        emit!(info, "process telemetry");
                    }
                }
                Err(err) => tracing::warn!(process = process_name, error = %err, "process telemetry capture failed"),
            }
        }
    });
}

#[derive(Debug)]
struct ProcessSnapshot {
    pid: u32,
    rss_mb: u64,
    vm_size_mb: u64,
    peak_rss_mb: u64,
    peak_vm_size_mb: u64,
    rss_anon_mb: u64,
    vm_data_mb: u64,
    anon_maps: u64,
    anon_rss_mb: u64,
    anon_128m_maps: u64,
    threads: u64,
    fd_count: u64,
}

impl ProcessSnapshot {
    fn capture() -> Result<Self, String> {
        let status = fs::read_to_string("/proc/self/status")
            .map_err(|err| format!("read /proc/self/status: {err}"))?;
        let kb = |k| status.lines().find_map(|l| prefixed_u64(l, k)).unwrap_or(0);
        let (anon_maps, anon_rss_kb, anon_128m_maps) = capture_anon_maps().unwrap_or_default();
        let fd_count = fs::read_dir("/proc/self/fd").ok()
            .and_then(|d| u64::try_from(d.filter_map(Result::ok).count()).ok()).unwrap_or(0);
        Ok(Self {
            pid: std::process::id(),
            rss_mb: kb("VmRSS") / 1024,
            vm_size_mb: kb("VmSize") / 1024,
            peak_rss_mb: kb("VmHWM") / 1024,
            peak_vm_size_mb: kb("VmPeak") / 1024,
            rss_anon_mb: kb("RssAnon") / 1024,
            vm_data_mb: kb("VmData") / 1024,
            anon_maps,
            anon_rss_mb: anon_rss_kb / 1024,
            anon_128m_maps,
            threads: kb("Threads"),
            fd_count,
        })
    }
}

fn capture_anon_maps() -> Result<(u64, u64, u64), String> {
    let smaps = fs::read_to_string("/proc/self/smaps")
        .map_err(|err| format!("read /proc/self/smaps: {err}"))?;
    let (mut maps, mut rss_kb, mut maps_128m) = (0_u64, 0_u64, 0_u64);
    let (mut anon, mut size, mut rss) = (false, 0_u64, 0_u64);
    let flush = |anon: bool, size: u64, rss: u64, maps: &mut u64, rss_kb: &mut u64, maps_128m: &mut u64| {
        if !anon { return; }
        *maps = maps.saturating_add(1);
        *rss_kb = rss_kb.saturating_add(rss);
        if size == 128 * 1024 { *maps_128m = maps_128m.saturating_add(1); }
    };
    for line in smaps.lines() {
        if is_smaps_header(line) {
            flush(anon, size, rss, &mut maps, &mut rss_kb, &mut maps_128m);
            anon = line.split_whitespace().count() <= 5;
            size = 0;
            rss = 0;
        } else if let Some(v) = prefixed_u64(line, "Size") {
            size = v;
        } else if let Some(v) = prefixed_u64(line, "Rss") {
            rss = v;
        }
    }
    flush(anon, size, rss, &mut maps, &mut rss_kb, &mut maps_128m);
    Ok((maps, rss_kb, maps_128m))
}

fn env_u64(name: &str) -> Option<u64> { std::env::var(name).ok()?.trim().parse().ok() }

fn is_smaps_header(line: &str) -> bool {
    line.split_whitespace().next()
        .and_then(|first| first.split_once('-'))
        .is_some_and(|(s, e)| !s.is_empty() && !e.is_empty()
            && s.bytes().all(|b| b.is_ascii_hexdigit())
            && e.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn prefixed_u64(line: &str, key: &str) -> Option<u64> {
    line.strip_prefix(key)?.strip_prefix(':')?.split_whitespace().next()?.parse().ok()
}
