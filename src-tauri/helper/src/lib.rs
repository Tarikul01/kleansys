//! The complete set of things KleanSys can do as root.
//!
//! The GUI never sends shell commands. It sends a list of [`PrivAction`]s, and
//! [`plan`] turns each into concrete steps after checking it against the live
//! system. The root helper calls `plan` itself, so a compromised GUI still
//! cannot remove the running kernel or an arbitrary file.

pub mod packages;
pub mod query;
pub mod sysfiles;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Installed location; must match `exec.path` in the Polkit policy.
pub const HELPER_PATH: &str = "/usr/lib/kleansys/kleansys-helper";
/// Prefix of machine-readable result lines on the helper's stdout.
pub const RESULT_PREFIX: &str = "::kleansys-result::";

pub const APT_GET: &str = "/usr/bin/apt-get";
pub const DPKG: &str = "/usr/bin/dpkg";
pub const DPKG_QUERY: &str = "/usr/bin/dpkg-query";
pub const SNAP: &str = "/usr/bin/snap";
pub const JOURNALCTL: &str = "/usr/bin/journalctl";
pub const SYSTEMCTL: &str = "/usr/bin/systemctl";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceVerb {
    Start,
    Stop,
    Enable,
    Disable,
}

impl ServiceVerb {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Enable => "enable",
            Self::Disable => "disable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PrivAction {
    AptClean,
    AptAutoremove,
    PurgeResidual {
        packages: Vec<String>,
    },
    /// `version` is a kernel ABI version such as `6.8.0-149`.
    PurgeKernel {
        version: String,
    },
    SnapRemove {
        name: String,
        revision: String,
    },
    JournalVacuum {
        days: u32,
    },
    /// Purge a package. `expected` is every package the user was told would go;
    /// APT wanting to remove anything else is refused.
    UninstallPackage {
        name: String,
        expected: Vec<String>,
    },
    UninstallSnap {
        name: String,
    },
    RemoveSystemFiles {
        paths: Vec<PathBuf>,
    },
    /// Empty logs that are still being written to.
    EmptyLogs {
        paths: Vec<PathBuf>,
    },
    Service {
        unit: String,
        verb: ServiceVerb,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ActionResult {
    pub index: usize,
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Exec { program: &'static str, args: Vec<String> },
    Unlink(Vec<PathBuf>),
    Empty(Vec<PathBuf>),
}

fn exec(program: &'static str, args: &[&str]) -> Step {
    Step::Exec {
        program,
        args: args.iter().map(|s| s.to_string()).collect(),
    }
}

/// Validate an action against the live system and expand it into steps.
pub fn plan(action: &PrivAction) -> Result<Vec<Step>, String> {
    match action {
        PrivAction::AptClean => Ok(vec![exec(APT_GET, &["clean"])]),
        PrivAction::AptAutoremove => {
            let removals = packages::autoremovable()?;
            packages::reject_running_kernel(&removals)?;
            if removals.is_empty() {
                return Ok(vec![]);
            }
            Ok(vec![exec(
                APT_GET,
                &["-y", "-o", "DPkg::Lock::Timeout=60", "autoremove"],
            )])
        }
        PrivAction::PurgeResidual { packages: wanted } => {
            let purgeable: Vec<String> = packages::residual_configs()?
                .purgeable
                .into_iter()
                .map(|p| p.name)
                .collect();
            if let Some(bad) = wanted.iter().find(|w| !purgeable.contains(w)) {
                return Err(format!("{bad} is not a purgeable residual package"));
            }
            if wanted.is_empty() {
                return Ok(vec![]);
            }
            let mut args = vec!["--purge".to_string(), "--".to_string()];
            args.extend(wanted.iter().cloned());
            Ok(vec![Step::Exec { program: DPKG, args }])
        }
        PrivAction::PurgeKernel { version } => {
            let report = packages::kernels()?;
            let kernel = report
                .removable
                .into_iter()
                .find(|k| &k.version == version)
                .ok_or_else(|| format!("kernel {version} is protected or not installed"))?;
            packages::check_kernel_purge(&kernel)?;
            let mut args: Vec<String> = ["-y", "-o", "DPkg::Lock::Timeout=60", "purge", "--"]
                .map(String::from)
                .to_vec();
            args.extend(kernel.packages);
            Ok(vec![Step::Exec { program: APT_GET, args }])
        }
        PrivAction::SnapRemove { name, revision } => {
            let known = packages::disabled_snaps()?;
            if !known.iter().any(|s| &s.name == name && &s.revision == revision) {
                return Err(format!("{name} revision {revision} is not a disabled snap"));
            }
            Ok(vec![exec(SNAP, &["remove", name, &format!("--revision={revision}")])])
        }
        PrivAction::UninstallPackage { name, expected } => {
            if let Some(extra) = packages::removal(name)?.iter().find(|p| !expected.contains(&p.name)) {
                return Err(format!("removing {name} would now also remove {}", extra.name));
            }
            Ok(vec![exec(
                APT_GET,
                &["-y", "-o", "DPkg::Lock::Timeout=60", "purge", "--", name],
            )])
        }
        PrivAction::UninstallSnap { name } => {
            if let Some(why) = packages::snap_protection(name) {
                return Err(format!("{name} is protected: {why}"));
            }
            if !packages::snap_apps()?.iter().any(|s| &s.name == name) {
                return Err(format!("{name} is not a removable snap app"));
            }
            Ok(vec![exec(SNAP, &["remove", "--purge", name])])
        }
        PrivAction::JournalVacuum { days } => {
            if !(1..=365).contains(days) {
                return Err("journal retention must be between 1 and 365 days".into());
            }
            Ok(vec![exec(JOURNALCTL, &[&format!("--vacuum-time={days}d")])])
        }
        PrivAction::RemoveSystemFiles { paths } => {
            for p in paths {
                sysfiles::validate(p)?;
            }
            Ok(if paths.is_empty() {
                vec![]
            } else {
                vec![Step::Unlink(paths.clone())]
            })
        }
        PrivAction::EmptyLogs { paths } => {
            for p in paths {
                sysfiles::validate_current_log(p)?;
            }
            Ok(if paths.is_empty() {
                vec![]
            } else {
                vec![Step::Empty(paths.clone())]
            })
        }
        PrivAction::Service { unit, verb } => {
            validate_unit(unit)?;
            if matches!(verb, ServiceVerb::Stop | ServiceVerb::Disable) && is_critical_unit(unit) {
                return Err(format!("{unit} is required for a working session and is protected"));
            }
            Ok(vec![exec(SYSTEMCTL, &[verb.as_str(), "--", unit])])
        }
    }
}

pub fn validate_unit(unit: &str) -> Result<(), String> {
    let valid = unit.len() <= 255
        && unit.ends_with(".service")
        && unit.len() > ".service".len()
        && !unit.starts_with(['-', '.'])
        && unit.chars().all(|c| c.is_ascii_alphanumeric() || "@:._\\-".contains(c));
    if valid {
        Ok(())
    } else {
        Err(format!("invalid service name: {unit:?}"))
    }
}

/// Units whose loss would end the session, break logins or disable Polkit.
pub fn is_critical_unit(unit: &str) -> bool {
    const EXACT: &[&str] = &[
        "dbus.service",
        "dbus-broker.service",
        "polkit.service",
        "polkitd.service",
        "display-manager.service",
        "gdm.service",
        "gdm3.service",
        "lightdm.service",
        "sddm.service",
        "accounts-daemon.service",
        "init.service",
    ];
    // resolved, networkd and timesyncd are left controllable on purpose.
    const PREFIX: &[&str] = &[
        "systemd-journald",
        "systemd-logind",
        "systemd-udevd",
        "systemd-user-sessions",
        "systemd-remount-fs",
        "systemd-fsck",
        "systemd-cryptsetup",
        "systemd-tmpfiles-setup",
        "systemd-modules-load",
        "user@",
        "user-runtime-dir@",
        "getty@",
        "lvm2-",
    ];
    EXACT.contains(&unit) || PREFIX.iter().any(|p| unit.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_names() {
        for ok in ["ssh.service", "getty@tty1.service", "dev-disk\\x2d1.service"] {
            assert!(validate_unit(ok).is_ok(), "{ok}");
        }
        for bad in [
            "--now.service",
            "ssh",
            ".service",
            "a b.service",
            "a;b.service",
            "../x.service",
            "x/y.service",
        ] {
            assert!(validate_unit(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn critical_units_cannot_be_stopped_but_can_be_started() {
        let act = |verb| {
            plan(&PrivAction::Service {
                unit: "dbus.service".into(),
                verb,
            })
        };
        assert!(act(ServiceVerb::Stop).is_err());
        assert!(act(ServiceVerb::Disable).is_err());
        assert!(act(ServiceVerb::Start).is_ok());
    }

    #[test]
    fn rejects_unknown_actions() {
        assert!(serde_json::from_str::<PrivAction>(r#"{"action":"shell","cmd":"id"}"#).is_err());
        assert!(plan(&PrivAction::JournalVacuum { days: 0 }).is_err());
        assert!(plan(&PrivAction::EmptyLogs {
            paths: vec!["/var/log/syslog".into(), "/etc/shadow".into()]
        })
        .is_err());
        assert!(plan(&PrivAction::UninstallSnap {
            name: "snap-store".into()
        })
        .is_err());
    }
}
