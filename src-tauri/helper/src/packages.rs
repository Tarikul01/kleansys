//! APT, dpkg, kernel and snap inventory. Shared by the scanner and the root
//! helper so that both sides apply exactly the same protection rules.

use crate::{query, APT_GET, DPKG_QUERY, SNAP};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    /// dpkg's Installed-Size, in bytes.
    pub size: u64,
}

#[derive(Debug, Clone)]
struct DpkgRow {
    status: String,
    name: String,
    size: u64,
}

fn dpkg_rows() -> Result<Vec<DpkgRow>, String> {
    let out = query::text(
        DPKG_QUERY,
        &[
            "-W",
            "-f",
            "${db:Status-Abbrev}\t${binary:Package}\t${Installed-Size}\n",
        ],
    )?;
    Ok(parse_dpkg(&out))
}

fn parse_dpkg(out: &str) -> Vec<DpkgRow> {
    out.lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            Some(DpkgRow {
                status: f.next()?.trim().to_string(),
                name: f.next()?.to_string(),
                size: f.next()?.trim().parse::<u64>().unwrap_or(0) * 1024,
            })
        })
        .collect()
}

fn bare(name: &str) -> &str {
    name.split(':').next().unwrap_or(name)
}

// ---------------------------------------------------------------- autoremove

pub fn autoremovable() -> Result<Vec<Package>, String> {
    let sim = query::text(APT_GET, &["-s", "autoremove"])?;
    let names = simulated(&sim, &["Remv", "Purg"]);
    if names.is_empty() {
        return Ok(vec![]);
    }
    let rows = dpkg_rows()?;
    Ok(names
        .into_iter()
        .map(|name| Package {
            size: rows.iter().find(|r| bare(&r.name) == bare(&name)).map_or(0, |r| r.size),
            name,
        })
        .collect())
}

fn simulated(out: &str, verbs: &[&str]) -> Vec<String> {
    out.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            verbs.contains(&w.next()?).then(|| w.next().map(String::from))?
        })
        .collect()
}

pub fn reject_running_kernel(removals: &[Package]) -> Result<(), String> {
    let running = running_release()?;
    let version = abi_version(&running).ok_or("cannot parse the running kernel release")?;
    match removals.iter().find(|p| has_version(&p.name, &version)) {
        Some(p) => Err(format!("refusing: this would remove {} of the running kernel", p.name)),
        None => Ok(()),
    }
}

// ---------------------------------------------------------- residual configs

/// Purging these runs maintainer scripts that may delete databases, container
/// storage or other service data, so they are never offered.
const DATA_BEARING: &[&str] = &[
    "postgresql",
    "mysql",
    "mariadb",
    "percona",
    "mongodb",
    "redis",
    "valkey",
    "influx",
    "couchdb",
    "slapd",
    "elasticsearch",
    "opensearch",
    "clickhouse",
    "rabbitmq",
    "neo4j",
    "cassandra",
    "grafana",
    "prometheus",
    "gitlab",
    "nextcloud",
    "libvirt",
    "lxd",
    "incus",
    "zabbix",
    "jenkins",
    "etcd",
    "minio",
    "vault",
    "consul",
    "docker",
    "containerd",
    "podman",
    "moby",
    "k3s",
    "kubelet",
    "samba",
    "bind9",
    "dovecot",
    "postfix",
    "exim",
    "cyrus",
    "ceph",
    "gluster",
];

#[derive(Debug, Default)]
pub struct Residual {
    pub purgeable: Vec<Package>,
    pub protected: Vec<String>,
}

pub fn residual_configs() -> Result<Residual, String> {
    let mut found = Residual::default();
    for row in dpkg_rows()?.into_iter().filter(|r| r.status == "rc") {
        if DATA_BEARING.iter().any(|d| row.name.contains(d)) {
            found.protected.push(row.name);
        } else {
            found.purgeable.push(Package {
                name: row.name,
                size: 0,
            });
        }
    }
    for pkg in &mut found.purgeable {
        let listed = query::text(DPKG_QUERY, &["-L", &pkg.name]).unwrap_or_default();
        pkg.size = listed
            .lines()
            .filter_map(|p| Path::new(p).symlink_metadata().ok())
            .filter(|m| m.is_file())
            .map(|m| disk_size(&m))
            .sum();
    }
    Ok(found)
}

pub fn disk_size(m: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.blocks() * 512
}

// ------------------------------------------------------------------- kernels

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kernel {
    pub version: String,
    pub packages: Vec<String>,
    pub size: u64,
}

#[derive(Debug, Default)]
pub struct KernelReport {
    pub running: String,
    pub fallback: Option<String>,
    pub removable: Vec<Kernel>,
}

pub fn running_release() -> Result<String, String> {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_string())
        .map_err(|e| format!("cannot read the running kernel release: {e}"))
}

/// `6.8.0-149-generic` -> `6.8.0-149`; `6.1.0-18-cloud-amd64` -> `6.1.0-18`.
fn abi_version(release: &str) -> Option<String> {
    let parts: Vec<&str> = release
        .split('-')
        .take_while(|p| p.starts_with(|c: char| c.is_ascii_digit()))
        .collect();
    (!parts.is_empty() && parts[0].contains('.')).then(|| parts.join("-"))
}

/// Whether a package name carries exactly this version (`-149` is not `-14`).
fn has_version(package: &str, version: &str) -> bool {
    bare(package)
        .split_once(&format!("-{version}"))
        .is_some_and(|(_, rest)| rest.is_empty() || rest.starts_with('-'))
}

fn natural_cmp(a: &str, b: &str) -> Ordering {
    let numbers = |s: &str| -> Vec<u64> {
        s.split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse().ok())
            .collect()
    };
    numbers(a).cmp(&numbers(b)).then_with(|| a.cmp(b))
}

pub fn kernels() -> Result<KernelReport, String> {
    let mut report = kernel_report(&dpkg_rows()?, &running_release()?);
    for k in &mut report.removable {
        // The initramfs is generated on install, so dpkg does not count it.
        if let Ok(dir) = std::fs::read_dir("/boot") {
            k.size += dir
                .flatten()
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .strip_prefix("initrd.img")
                        .is_some_and(|r| has_version(r, &k.version))
                })
                .filter_map(|e| e.metadata().ok())
                .map(|m| disk_size(&m))
                .sum::<u64>();
        }
    }
    Ok(report)
}

fn kernel_report(rows: &[DpkgRow], running: &str) -> KernelReport {
    let mut report = KernelReport {
        running: running.to_string(),
        ..Default::default()
    };
    let Some(active) = abi_version(running) else {
        return report;
    };

    // "hi" is an installed package on hold.
    let installed: Vec<&DpkgRow> = rows.iter().filter(|r| r.status == "ii" || r.status == "hi").collect();
    let mut versions: BTreeMap<String, bool> = BTreeMap::new();
    for row in &installed {
        let name = bare(&row.name);
        if let Some(rest) = name.strip_prefix("linux-image-") {
            let rest = rest.strip_prefix("unsigned-").unwrap_or(rest);
            if let Some(v) = abi_version(rest) {
                *versions.entry(v).or_default() |= row.status == "hi";
            }
        }
    }
    // If the running kernel is not a known package (custom build, container),
    // nothing can be proven safe, so nothing is offered.
    if versions.remove(&active).is_none() {
        return report;
    }
    let mut others: Vec<(String, bool)> = versions.into_iter().collect();
    others.sort_by(|a, b| natural_cmp(&b.0, &a.0));
    if others.is_empty() {
        return report;
    }
    report.fallback = Some(others.remove(0).0);

    for (version, held) in others {
        let pkgs: Vec<&&DpkgRow> = installed
            .iter()
            .filter(|r| r.name.starts_with("linux-") && has_version(&r.name, &version))
            .collect();
        if held || pkgs.iter().any(|p| p.status == "hi") {
            continue;
        }
        report.removable.push(Kernel {
            size: pkgs.iter().map(|p| p.size).sum(),
            packages: pkgs.iter().map(|p| p.name.clone()).collect(),
            version,
        });
    }
    report
}

/// Dry-run the purge and refuse if APT would touch anything besides this kernel,
/// for example a meta package that delivers future kernel updates.
pub fn check_kernel_purge(kernel: &Kernel) -> Result<(), String> {
    let mut args = vec!["-s".to_string(), "purge".into(), "--".into()];
    args.extend(kernel.packages.iter().cloned());
    let sim = query::text(APT_GET, &args)?;
    reject_running_kernel(
        &simulated(&sim, &["Remv", "Purg"])
            .into_iter()
            .map(|name| Package { name, size: 0 })
            .collect::<Vec<_>>(),
    )?;
    if let Some(extra) = simulated(&sim, &["Remv", "Purg"])
        .iter()
        .find(|n| !kernel.packages.iter().any(|p| bare(p) == bare(n)))
    {
        return Err(format!("removing kernel {} would also remove {extra}", kernel.version));
    }
    if let Some(new) = simulated(&sim, &["Inst"]).first() {
        return Err(format!("removing kernel {} would install {new}", kernel.version));
    }
    Ok(())
}

// --------------------------------------------------------------------- snaps

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapRevision {
    pub name: String,
    pub revision: String,
    pub size: u64,
}

pub fn disabled_snaps() -> Result<Vec<SnapRevision>, String> {
    if !Path::new(SNAP).exists() {
        return Ok(vec![]);
    }
    let mut snaps = parse_snaps(&query::text(SNAP, &["list", "--all"])?);
    for s in &mut snaps {
        s.size = std::fs::metadata(format!("/var/lib/snapd/snaps/{}_{}.snap", s.name, s.revision))
            .map(|m| disk_size(&m))
            .unwrap_or(0);
    }
    Ok(snaps)
}

fn parse_snaps(out: &str) -> Vec<SnapRevision> {
    let safe = |s: &str| !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    out.lines()
        .skip(1)
        .filter_map(|line| {
            let c: Vec<&str> = line.split_whitespace().collect();
            let disabled = c.len() >= 6 && c.last()?.split(',').any(|n| n == "disabled");
            (disabled && safe(c[0]) && safe(c[2])).then(|| SnapRevision {
                name: c[0].into(),
                revision: c[2].into(),
                size: 0,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(spec: &[(&str, &str)]) -> Vec<DpkgRow> {
        spec.iter()
            .map(|(s, n)| DpkgRow {
                status: s.to_string(),
                name: n.to_string(),
                size: 1024,
            })
            .collect()
    }

    fn removable(r: &KernelReport) -> Vec<&str> {
        r.removable.iter().map(|k| k.version.as_str()).collect()
    }

    #[test]
    fn abi_versions() {
        assert_eq!(abi_version("6.8.0-163-generic").as_deref(), Some("6.8.0-163"));
        assert_eq!(abi_version("6.1.0-18-cloud-amd64").as_deref(), Some("6.1.0-18"));
        assert_eq!(abi_version("6.12.43+deb13-amd64").as_deref(), Some("6.12.43+deb13"));
        assert_eq!(abi_version("generic-hwe-22.04"), None);
        assert_eq!(abi_version("amd64"), None);
    }

    #[test]
    fn version_match_respects_boundaries() {
        assert!(has_version("linux-image-6.8.0-14-generic", "6.8.0-14"));
        assert!(has_version("linux-hwe-6.8-headers-6.8.0-149", "6.8.0-149"));
        assert!(!has_version("linux-image-6.8.0-149-generic", "6.8.0-14"));
        assert!(!has_version("linux-image-16.8.0-14-generic", "6.8.0-14"));
    }

    #[test]
    fn keeps_running_and_newest_other() {
        let r = kernel_report(
            &rows(&[
                ("ii", "linux-image-6.8.0-9-generic"),
                ("ii", "linux-modules-6.8.0-9-generic"),
                ("ii", "linux-image-6.8.0-100-generic"),
                ("ii", "linux-image-6.8.0-90-generic"),
                ("ii", "linux-headers-6.8.0-9"),
                ("ii", "linux-image-generic"),
                ("rc", "linux-image-6.8.0-5-generic"),
            ]),
            "6.8.0-90-generic",
        );
        assert_eq!(r.fallback.as_deref(), Some("6.8.0-100"));
        assert_eq!(removable(&r), ["6.8.0-9"]);
        assert_eq!(r.removable[0].packages.len(), 3);
    }

    #[test]
    fn two_kernels_leave_nothing_to_remove() {
        let r = kernel_report(
            &rows(&[
                ("ii", "linux-image-6.8.0-1-generic"),
                ("ii", "linux-image-6.8.0-2-generic"),
            ]),
            "6.8.0-2-generic",
        );
        assert!(r.removable.is_empty());
    }

    #[test]
    fn unknown_running_kernel_disables_removal() {
        let r = kernel_report(
            &rows(&[
                ("ii", "linux-image-6.8.0-1-generic"),
                ("ii", "linux-image-6.8.0-2-generic"),
                ("ii", "linux-image-6.8.0-3-generic"),
            ]),
            "6.9.1-custom",
        );
        assert!(r.removable.is_empty());
    }

    #[test]
    fn held_kernels_are_kept() {
        let r = kernel_report(
            &rows(&[
                ("hi", "linux-image-6.8.0-1-generic"),
                ("ii", "linux-image-6.8.0-2-generic"),
                ("ii", "linux-image-6.8.0-3-generic"),
            ]),
            "6.8.0-3-generic",
        );
        assert!(r.removable.is_empty());
    }

    #[test]
    fn snap_parsing() {
        let out = "Name Version Rev Tracking Publisher Notes\n\
                   core22 20261106 3177 latest/stable canonical** base\n\
                   core22 20240823 1612 latest/stable canonical** base,disabled\n\
                   foo 1 x3 - - disabled\n";
        let s = parse_snaps(out);
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].name.as_str(), s[0].revision.as_str()), ("core22", "1612"));
        assert_eq!(s[1].revision, "x3");
    }

    #[test]
    fn apt_simulation_parsing() {
        let sim = "Reading package lists...\nRemv libfoo [1.0]\nPurg bar* [2]\nInst baz (3)\n";
        assert_eq!(simulated(sim, &["Remv", "Purg"]), ["libfoo", "bar*"]);
        assert_eq!(simulated(sim, &["Inst"]), ["baz"]);
    }
}
