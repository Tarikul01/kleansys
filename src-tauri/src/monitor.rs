//! Live hardware telemetry, polled by the dashboard.

use kleansys_helper::query;
use serde::Serialize;
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use sysinfo::{Components, CpuRefreshKind, MemoryRefreshKind, Networks, RefreshKind, System};
use tauri::State;

const SENSOR_POLL: Duration = Duration::from_secs(5);
const GPU_POLL: Duration = Duration::from_secs(10);
const NVIDIA_SMI: &str = if cfg!(windows) {
    r"C:\Windows\System32\nvidia-smi.exe"
} else {
    "/usr/bin/nvidia-smi"
};

#[derive(Default)]
pub struct MonitorState(Mutex<Option<Monitor>>);

struct Monitor {
    sys: System,
    networks: Networks,
    components: Components,
    #[cfg(windows)]
    drives: sysinfo::Disks,
    sensors_read: Instant,
    last: Option<Sample>,
    nvidia: Option<(Instant, Option<f32>)>,
}

#[derive(Clone, Copy)]
struct Sample {
    at: Instant,
    rx: u64,
    tx: u64,
    read: u64,
    write: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Metrics {
    cpu_total: f32,
    cpu_cores: Vec<f32>,
    memory: Capacity,
    swap: Capacity,
    disks: Vec<DiskCapacity>,
    net_down: u64,
    net_up: u64,
    disk_read: u64,
    disk_write: u64,
    cpu_temp: Option<f32>,
    gpu_temp: Option<f32>,
    uptime: u64,
    load: [f64; 3],
}

#[derive(Serialize)]
pub struct Capacity {
    used: u64,
    total: u64,
}

#[derive(Serialize)]
pub struct DiskCapacity {
    label: String,
    used: u64,
    total: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    distro: String,
    kernel: String,
    hostname: String,
    cpu_model: String,
    cores: usize,
    arch: String,
    memory: u64,
}

#[tauri::command]
pub async fn system_info() -> Result<SystemInfo, String> {
    let sys = System::new_with_specifics(
        RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::nothing())
            .with_memory(MemoryRefreshKind::nothing().with_ram()),
    );
    Ok(SystemInfo {
        distro: System::long_os_version().unwrap_or_else(|| std::env::consts::OS.into()),
        kernel: System::kernel_version().unwrap_or_default(),
        hostname: System::host_name().unwrap_or_default(),
        cpu_model: sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .unwrap_or_default(),
        cores: sys.cpus().len(),
        arch: System::cpu_arch(),
        memory: sys.total_memory(),
    })
}

#[tauri::command]
pub async fn metrics(state: State<'_, MonitorState>) -> Result<Metrics, String> {
    let mut guard = state.0.lock().map_err(|e| e.to_string())?;
    Ok(guard.get_or_insert_with(Monitor::new).sample())
}

impl Monitor {
    fn new() -> Self {
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        // CPU load is a difference between two readings.
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        Self {
            sys,
            networks: Networks::new_with_refreshed_list(),
            components: Components::new_with_refreshed_list(),
            #[cfg(windows)]
            drives: sysinfo::Disks::new_with_refreshed_list(),
            sensors_read: Instant::now(),
            last: None,
            nvidia: None,
        }
    }

    fn sample(&mut self) -> Metrics {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        self.networks.refresh(true);
        // Sensors are slow to read and temperatures change slowly.
        if self.sensors_read.elapsed() >= SENSOR_POLL {
            self.components.refresh(false);
            self.sensors_read = Instant::now();
        }

        let (rx, tx) = self.network_totals();
        #[cfg(windows)]
        let (read, write) = self.drive_totals();
        #[cfg(unix)]
        let (read, write) = fs::read_to_string("/proc/diskstats")
            .map(|s| disk_totals(&s, is_physical_disk))
            .unwrap_or_default();
        let now = Sample {
            at: Instant::now(),
            rx,
            tx,
            read,
            write,
        };
        let rate = |get: fn(&Sample) -> u64| match &self.last {
            Some(prev) => {
                let secs = now.at.duration_since(prev.at).as_secs_f64().max(0.001);
                (get(&now).saturating_sub(get(prev)) as f64 / secs) as u64
            }
            None => 0,
        };
        let (net_down, net_up) = (rate(|s| s.rx), rate(|s| s.tx));
        let (disk_read, disk_write) = (rate(|s| s.read), rate(|s| s.write));
        self.last = Some(now);

        let load = System::load_average();
        Metrics {
            cpu_total: self.sys.global_cpu_usage(),
            cpu_cores: self.sys.cpus().iter().map(|c| c.cpu_usage()).collect(),
            memory: Capacity {
                used: self.sys.total_memory().saturating_sub(self.sys.available_memory()),
                total: self.sys.total_memory(),
            },
            swap: Capacity {
                used: self.sys.used_swap(),
                total: self.sys.total_swap(),
            },
            #[cfg(windows)]
            disks: self.drives(),
            #[cfg(unix)]
            disks: disks(),
            net_down,
            net_up,
            disk_read,
            disk_write,
            cpu_temp: self.temperature(&[
                "k10temp tctl",
                "k10temp tdie",
                "zenpower",
                "coretemp package",
                "coretemp",
                "cpu",
                "acpitz",
            ]),
            gpu_temp: self
                .temperature(&["amdgpu edge", "amdgpu", "radeon", "nouveau", "xe pkg", "i915"])
                .or_else(|| self.nvidia_temp()),
            uptime: System::uptime(),
            load: [load.one, load.five, load.fifteen],
        }
    }

    /// Fixed drives, as Windows numbers them.
    #[cfg(windows)]
    fn drives(&self) -> Vec<DiskCapacity> {
        let fixed = self.drives.iter().filter(|d| !d.is_removable() && d.total_space() > 0);
        fixed
            .map(|d| DiskCapacity {
                label: d.mount_point().to_string_lossy().trim_end_matches('\\').to_string(),
                used: d.total_space().saturating_sub(d.available_space()),
                total: d.total_space(),
            })
            .collect()
    }

    #[cfg(windows)]
    fn drive_totals(&mut self) -> (u64, u64) {
        self.drives.refresh(true);
        self.drives
            .iter()
            .map(|d| d.usage())
            .fold((0, 0), |(r, w), u| (r + u.total_read_bytes, w + u.total_written_bytes))
    }

    /// Windows lists its filter drivers as "Ethernet-QoS Packet Scheduler-0000"
    /// beside "Ethernet", with the same traffic.
    #[cfg(windows)]
    fn network_totals(&self) -> (u64, u64) {
        let names: Vec<&String> = self.networks.keys().collect();
        let copy = |n: &str| {
            names
                .iter()
                .any(|m| n.strip_prefix(m.as_str()).is_some_and(|r| r.starts_with('-')))
        };
        let own = |n: &str| !copy(n) && !["Loopback", "vEthernet"].iter().any(|p| n.starts_with(p));
        self.networks
            .iter()
            .filter(|(n, _)| own(n))
            .fold((0, 0), |(r, t), (_, d)| {
                (r + d.total_received(), t + d.total_transmitted())
            })
    }

    /// Physical interfaces only, so VPN and container traffic is not counted twice.
    #[cfg(unix)]
    fn network_totals(&self) -> (u64, u64) {
        let sum = |physical: bool| {
            self.networks
                .iter()
                .filter(|(n, _)| {
                    n.as_str() != "lo" && (!physical || Path::new(&format!("/sys/class/net/{n}/device")).exists())
                })
                .fold((0u64, 0u64, 0usize), |(r, t, c), (_, d)| {
                    (r + d.total_received(), t + d.total_transmitted(), c + 1)
                })
        };
        let (r, t, count) = sum(true);
        if count > 0 {
            (r, t)
        } else {
            let (r, t, _) = sum(false);
            (r, t)
        }
    }

    /// First match in order of preference.
    fn temperature(&self, labels: &[&str]) -> Option<f32> {
        labels.iter().find_map(|wanted| {
            self.components
                .iter()
                .filter(|c| c.label().to_lowercase().starts_with(wanted))
                .find_map(|c| c.temperature().filter(|t| t.is_finite() && *t > 0.0))
        })
    }

    /// The proprietary NVIDIA driver exposes no hwmon sensor.
    fn nvidia_temp(&mut self) -> Option<f32> {
        if let Some((at, value)) = self.nvidia {
            if at.elapsed() < GPU_POLL {
                return value;
            }
        }
        let value = Path::new(NVIDIA_SMI)
            .exists()
            .then(|| {
                query::run(
                    NVIDIA_SMI,
                    &["--query-gpu=temperature.gpu", "--format=csv,noheader"],
                    Duration::from_secs(2),
                )
                .ok()
            })
            .flatten()
            .and_then(|o| o.stdout.lines().next()?.trim().parse().ok());
        self.nvidia = Some((Instant::now(), value));
        value
    }
}

#[cfg(unix)]
fn is_physical_disk(name: &str) -> bool {
    !["loop", "ram", "dm-", "md", "zram", "sr", "fd"]
        .iter()
        .any(|p| name.starts_with(p))
        && Path::new("/sys/block").join(name).exists()
}

/// Total bytes (read, written) over whole disks; /proc/diskstats uses 512-byte sectors.
#[cfg(unix)]
fn disk_totals(stats: &str, include: impl Fn(&str) -> bool) -> (u64, u64) {
    stats.lines().fold((0, 0), |(r, w), line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 10 || !include(f[2]) {
            return (r, w);
        }
        let n = |i: usize| f[i].parse::<u64>().unwrap_or(0) * 512;
        (r + n(5), w + n(9))
    })
}

#[cfg(unix)]
fn disks() -> Vec<DiskCapacity> {
    let capacity = |label, path: &Path| {
        let s = nix::sys::statvfs::statvfs(path).ok()?;
        let unit = s.fragment_size() as u64;
        let used = (s.blocks() as u64).saturating_sub(s.blocks_free() as u64) * unit;
        // Like df: space reserved for root is neither used nor available.
        Some(DiskCapacity {
            label: String::from(label),
            used,
            total: used + s.blocks_available() as u64 * unit,
        })
    };
    let mut out: Vec<DiskCapacity> = capacity("Root", Path::new("/")).into_iter().collect();
    if let Ok(home) = crate::safety::home() {
        let dev = |p: &Path| fs::metadata(p).map(|m| m.dev()).ok();
        if dev(&home) != dev(Path::new("/")) {
            out.extend(capacity("Home", &home));
        }
    }
    out
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn diskstats() {
        let s = "259 0 nvme0n1 10 0 100 5 20 0 200 9 0 0 0\n259 1 nvme0n1p1 1 0 50 5 2 0 60 9 0 0 0\n7 0 loop0 1 0 8 0 0 0 0 0 0 0 0";
        assert_eq!(disk_totals(s, |n| n == "nvme0n1"), (100 * 512, 200 * 512));
    }
}
