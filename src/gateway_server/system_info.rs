//! A wire-compatible aggregate snapshot, not a host inventory. This
//! listener runs Rust, not Node. Do not resolve names, enumerate disks,
//! run commands, query interfaces or include environment-derived strings.
use super::*;

pub(super) const SUPPORTED: bool = cfg!(any(windows, target_os = "linux"));

#[derive(Debug, PartialEq)]
struct Memory {
    total: u64,
    free: u64,
}
#[cfg(any(windows, target_os = "linux", test))]
impl Memory {
    fn checked(total: u64, free: u64) -> Option<Self> {
        // JSON integers consumed by JavaScript clients must be exact.
        (total > 0 && total < (1_u64 << 53) && free <= total).then_some(Self { total, free })
    }
}

#[cfg(windows)]
fn memory() -> Option<Memory> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut stats = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>().try_into().ok()?,
        ..Default::default()
    };
    // SAFETY: stats is a fully initialized, aligned, uniquely borrowed
    // Windows ABI value. dwLength matches its exact byte size. Kernel32
    // writes synchronously and does not retain the pointer. Only consume
    // the aggregate physical counters after successful completion.
    if unsafe { GlobalMemoryStatusEx(&mut stats) } == 0 {
        return None;
    }
    Memory::checked(stats.ullTotalPhys, stats.ullAvailPhys)
}

#[cfg(any(target_os = "linux", test))]
fn meminfo(source: &str) -> Option<Memory> {
    let read = |name: &str| {
        let mut fields = source
            .lines()
            .find_map(|line| line.strip_prefix(name))?
            .split_ascii_whitespace();
        let n = fields.next()?.parse::<u64>().ok()?;
        if fields.next() != Some("kB") || fields.next().is_some() {
            return None;
        }
        n.checked_mul(1024)
    };
    let total = read("MemTotal:")?;
    let free = if source.lines().any(|line| line.starts_with("MemAvailable:")) {
        read("MemAvailable:")?
    } else {
        read("MemFree:")?
    };
    Memory::checked(total, free)
}

#[cfg(target_os = "linux")]
fn memory() -> Option<Memory> {
    use std::io::Read;
    let mut sample = String::new();
    std::fs::File::open("/proc/meminfo")
        .ok()?
        .take(4096)
        .read_to_string(&mut sample)
        .ok()?;
    // Ignore a possibly truncated last line.
    let (complete, _) = sample.rsplit_once('\n')?;
    meminfo(complete)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn memory() -> Option<Memory> {
    None
}

struct Snapshot {
    platform: &'static str,
    arch: &'static str,
    pid: u32,
    uptime: u64,
    cpu_count: usize,
    memory: Memory,
}
impl Snapshot {
    fn sample(started: std::time::Instant) -> Option<Self> {
        let platform = match std::env::consts::OS {
            "windows" => "win32",
            other => other,
        };
        let arch = match std::env::consts::ARCH {
            "x86" => "ia32",
            "x86_64" => "x64",
            "aarch64" => "arm64",
            other => other,
        };
        Some(Self {
            platform,
            arch,
            pid: std::process::id(),
            uptime: started.elapsed().as_millis().try_into().ok()?,
            cpu_count: std::thread::available_parallelism().ok()?.get(),
            memory: memory()?,
        })
    }
    fn project(&self) -> Value {
        // The empty strings are intentional redactions / not applicable,
        // not placeholders for an invented Node version or host identity.
        json!({
            "machineName":"","hostname":"","release":"","nodeVersion":"",
            "platform":self.platform,"arch":self.arch,
            "osLabel":format!("{} {}",self.platform,self.arch),
            "pid":self.pid,"uptimeMs":self.uptime,"cpuCount":self.cpu_count,
            "memoryTotalBytes":self.memory.total,"memoryFreeBytes":self.memory.free
        })
    }
}

fn result(params: &Value, sample: impl FnOnce() -> Option<Snapshot>) -> RpcDispatchOutcome {
    if !params.as_object().is_some_and(|p| p.is_empty()) {
        return RpcDispatchOutcome::Error {
            code: 400,
            message: "invalid system.info parameters".into(),
            details: None,
        };
    }
    match sample() {
        Some(metrics) => RpcDispatchOutcome::Handled(metrics.project()),
        None => RpcDispatchOutcome::Error {
            code: 503,
            message: "system counters unavailable".into(),
            details: None,
        },
    }
}

pub(super) fn collect(params: &Value, started: std::time::Instant) -> RpcDispatchOutcome {
    result(params, || Snapshot::sample(started))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_are_aggregate_exact_kib_and_fail_closed() {
        assert_eq!(
            meminfo("MemTotal: 4096 kB\nMemAvailable: 1024 kB\nMemFree: 512 kB"),
            Some(Memory {
                total: 4194304,
                free: 1048576
            })
        );
        assert_eq!(
            meminfo("MemTotal: 1024 kB\nMemFree: 1 kB"),
            Some(Memory {
                total: 1048576,
                free: 1024
            })
        );
        for invalid in [
            "",
            "MemTotal: 0 kB\nMemFree: 0 kB",
            "MemTotal: 32 kB\nMemFree: 33 kB",
            "MemTotal: 32 kB\nMemAvailable: 12 MB\nMemFree: 1 kB",
            "MemTotal: 18446744073709551615 kB\nMemFree: 0 kB",
            "MemTotal: 8796093022208 kB\nMemFree: 0 kB",
            "MemTotal: 128 kB\nMemAvailable: 12 kB data",
        ] {
            assert!(meminfo(invalid).is_none());
        }
    }

    #[test]
    fn empty_request_only_and_no_extra_disclosures() {
        for params in [
            Value::Null,
            json!([]),
            json!({"path":"/"}),
            json!({"host":true}),
        ] {
            assert!(matches!(
                result(&params, || panic!("sampled invalid request")),
                RpcDispatchOutcome::Error { code: 400, .. }
            ));
        }
        assert!(matches!(
            result(&json!({}), || None),
            RpcDispatchOutcome::Error { code: 503, .. }
        ));
        let RpcDispatchOutcome::Handled(v) = result(&json!({}), || {
            Some(Snapshot {
                platform: "linux",
                arch: "arm64",
                pid: 17,
                uptime: 111,
                cpu_count: 3,
                memory: Memory {
                    total: 1024,
                    free: 128,
                },
            })
        }) else {
            panic!("missing snapshot")
        };
        assert_eq!(
            v,
            json!({
                "machineName":"","hostname":"","release":"","nodeVersion":"",
                "platform":"linux","arch":"arm64","osLabel":"linux arm64",
                "pid":17,"uptimeMs":111,"cpuCount":3,
                "memoryTotalBytes":1024,"memoryFreeBytes":128,
            })
        );
        println!("system-info-fixture:{}", json!([v]));
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn real_counters_and_scopes_are_distinct_from_the_fixtures() {
        let RpcDispatchOutcome::Handled(v) = collect(&json!({}), std::time::Instant::now()) else {
            panic!("missing native counters")
        };
        assert_eq!(v["pid"], std::process::id());
        assert!(v["cpuCount"].as_u64().unwrap() > 0);
        let total = v["memoryTotalBytes"].as_u64().unwrap();
        assert!(total > 0 && v["memoryFreeBytes"].as_u64().unwrap() <= total);
        for role in ["node", "other"] {
            assert!(check_method(Wire::V4, "system.info", role, &[ADMIN_SCOPE.into()]).is_some());
        }
        assert!(check_method(Wire::V4, "system.info", "operator", &[]).is_some());
        assert!(check_method(Wire::V4, "system.info", "operator", &[READ_SCOPE.into()]).is_none());
        assert!(check_method(
            Wire::Legacy,
            "system.info",
            "operator",
            &[ADMIN_SCOPE.into()]
        )
        .is_some());
        assert!(private_data_denied(
            &ResolvedGatewayAuth::None,
            "SYSTEM.INFO"
        ));
    }
}
