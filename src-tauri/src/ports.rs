//! Which program listens on which TCP port, and stopping it to free the port.

use crate::{fsutil, runner};
use kleansys_helper::query;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind, Users};
use tauri::AppHandle;

/// How long a program gets to finish its work before it counts as still running.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A development server or another program started from a project.
    Project,
    Container,
    /// Some other program of the user.
    App,
    /// Belongs to the system or another user; never stopped here.
    System,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PortRow {
    /// Names exactly these processes or this container; it changes when they do.
    id: String,
    port: u16,
    kind: Kind,
    name: String,
    /// The program itself, where `name` is a project.
    program: String,
    folder: Option<String>,
    command: String,
    user: String,
    pids: Vec<u32>,
    /// Other computers can reach it, unless a firewall stops them.
    network: bool,
    #[serde(skip)]
    container: Option<String>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Freed,
    /// It ignored the request; only force will stop it.
    StillRunning,
    /// Something, such as a process manager, started it again.
    Restarted,
}

/// One listening socket.
#[derive(Clone, Debug, PartialEq)]
struct Socket {
    port: u16,
    ip: IpAddr,
    /// Unknown for programs of other users on Linux.
    pid: Option<u32>,
    uid: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
struct Published {
    ports: std::ops::RangeInclusive<u16>,
    id: String,
    name: String,
    project: Option<String>,
    image: String,
}

#[tauri::command]
pub async fn list_ports() -> Result<Vec<PortRow>, String> {
    tauri::async_runtime::spawn_blocking(list)
        .await
        .map_err(|e| e.to_string())?
}

/// Free a port by stopping the program or container that `list_ports` reported as `id`.
#[tauri::command]
pub async fn stop_port(app: AppHandle, port: u16, id: String, force: bool) -> Result<Outcome, String> {
    let row = tauri::async_runtime::spawn_blocking(move || find(port, &id))
        .await
        .map_err(|e| e.to_string())??;
    let Some(row) = row else {
        return Ok(Outcome::Freed);
    };
    if let Some(container) = row.container {
        let docker = runner::find_tool("docker").ok_or("Docker was not found.")?;
        let args = ["container", "stop", &container].map(String::from);
        let done = runner::stream(&app, &docker.to_string_lossy(), &args, None).await?;
        return if done.success() {
            Ok(Outcome::Freed)
        } else {
            Err(done.error())
        };
    }
    tauri::async_runtime::spawn_blocking(move || stop(&row, force))
        .await
        .map_err(|e| e.to_string())?
}

/// The row to stop, or nothing if the port is free by now.
fn find(port: u16, id: &str) -> Result<Option<PortRow>, String> {
    let mut rows = list()?;
    rows.retain(|r| r.port == port);
    if rows.is_empty() {
        return Ok(None);
    }
    let row = rows
        .into_iter()
        .find(|r| r.id == id)
        .ok_or("Another program uses this port now. Check the list and try again.")?;
    if row.kind == Kind::System {
        return Err("This port belongs to the system, so KleanSys does not stop it.".into());
    }
    Ok(Some(row))
}

fn stop(row: &PortRow, force: bool) -> Result<Outcome, String> {
    let before: HashSet<Option<u32>> = holders(row.port)?;
    let pids: Vec<Pid> = row.pids.iter().map(|p| Pid::from_u32(*p)).collect();
    let sys = processes(&pids);
    for process in pids.iter().filter_map(|p| sys.process(*p)) {
        // The id holds the start times, so a reused PID is not touched.
        if !row.id.contains(&token(process)) {
            continue;
        }
        // Console programs on Windows cannot be asked to exit.
        if force || (cfg!(windows) && row.kind == Kind::Project) {
            process.kill();
        } else {
            fsutil::ask_to_exit(process);
        }
    }
    let ours = |held: &HashSet<Option<u32>>| row.pids.iter().any(|p| held.contains(&Some(*p)));
    let started = Instant::now();
    while ours(&holders(row.port)?) {
        if started.elapsed() > PATIENCE {
            return if force {
                Err("The program could not be stopped.".into())
            } else {
                Ok(Outcome::StillRunning)
            };
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    // Process managers need a moment to start it again.
    std::thread::sleep(Duration::from_millis(1200));
    let back = holders(row.port)?.iter().any(|p| !before.contains(p));
    Ok(if back { Outcome::Restarted } else { Outcome::Freed })
}

fn holders(port: u16) -> Result<HashSet<Option<u32>>, String> {
    Ok(sockets()?
        .into_iter()
        .filter(|s| s.port == port)
        .map(|s| s.pid)
        .collect())
}

fn processes(pids: &[Pid]) -> System {
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(pids),
        true,
        ProcessRefreshKind::nothing()
            .without_tasks()
            .with_user(UpdateKind::Always)
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
            .with_cwd(UpdateKind::Always),
    );
    sys
}

/// Identifies a process even if its PID is reused.
fn token(p: &Process) -> String {
    format!("p{}.{};", p.pid(), p.start_time())
}

fn list() -> Result<Vec<PortRow>, String> {
    let sockets = sockets()?;
    let mut pids: Vec<Pid> = sockets.iter().filter_map(|s| s.pid).map(Pid::from_u32).collect();
    pids.sort();
    pids.dedup();
    let sys = processes(&pids);
    let users = user_names();
    let me = fsutil::me();
    let home = crate::safety::home().ok();
    let owner = |s: &Socket| s.pid.and_then(|p| sys.process(Pid::from_u32(p)));
    let mine = |p: &Process| me.is_some() && p.user_id() == me.as_ref();
    let forwarder = |s: &Socket| owner(s).is_none_or(|p| !mine(p) || is_forwarder(&program(p)));

    let published = if sockets.iter().any(forwarder) {
        containers()
    } else {
        vec![]
    };

    // One row per port and program: workers share a port, and one program often
    // listens on IPv4 and IPv6.
    let mut rows: HashMap<(u16, String), PortRow> = HashMap::new();
    for s in &sockets {
        let process = owner(s);
        let container = published.iter().find(|c| c.ports.contains(&s.port) && forwarder(s));
        let mut row = match (container, process) {
            (Some(c), _) => PortRow {
                id: format!("c{}", c.id),
                port: s.port,
                kind: Kind::Container,
                name: c.name.clone(),
                program: c.image.clone(),
                folder: None,
                command: String::new(),
                user: c.project.clone().unwrap_or_default(),
                pids: vec![],
                network: false,
                container: Some(c.id.clone()),
            },
            (None, Some(p)) => {
                let mut row = describe(s.port, p, mine(p), home.as_deref());
                row.user = p
                    .user_id()
                    .and_then(|u| users.get(&u.to_string()))
                    .cloned()
                    .unwrap_or_default();
                row
            }
            (None, None) => PortRow {
                id: format!("s{}", s.uid.unwrap_or_default()),
                port: s.port,
                kind: Kind::System,
                name: String::new(),
                program: String::new(),
                folder: None,
                command: String::new(),
                user: s
                    .uid
                    .and_then(|u| users.get(&u.to_string()))
                    .cloned()
                    .unwrap_or_default(),
                pids: s.pid.into_iter().collect(),
                network: false,
                container: None,
            },
        };
        row.network = !s.ip.to_canonical().is_loopback();
        // Processes of one program are told apart by neither name nor folder.
        let group = if row.pids.is_empty() || row.kind == Kind::System {
            row.id.clone()
        } else {
            format!("{}\n{}", row.program, row.folder.as_deref().unwrap_or_default())
        };
        rows.entry((s.port, group))
            .and_modify(|r| {
                r.network |= row.network;
                if !r.pids.iter().any(|p| row.pids.contains(p)) {
                    r.pids.append(&mut row.pids.clone());
                    if row.id.starts_with('p') {
                        r.id.push_str(&row.id);
                    }
                }
            })
            .or_insert(row);
    }
    let mut rows: Vec<PortRow> = rows.into_values().collect();
    for r in &mut rows {
        if r.id.starts_with('p') {
            // Sockets come in no fixed order, but the id has to stay the same.
            let mut parts: Vec<&str> = r.id.split_inclusive(';').collect();
            parts.sort_unstable();
            r.id = parts.concat();
        }
    }
    rows.sort_by(|a, b| (a.port, &a.id).cmp(&(b.port, &b.id)));
    Ok(rows)
}

/// Windows shows the program itself, so nobody has to guess from the user.
fn user_names() -> HashMap<String, String> {
    if cfg!(windows) {
        return HashMap::new();
    }
    Users::new_with_refreshed_list()
        .list()
        .iter()
        .map(|u| (u.id().to_string(), u.name().to_string()))
        .collect()
}

/// The file name of the program. The process name will not do: Node.js calls its
/// main thread "MainThread".
fn program(p: &Process) -> String {
    p.exe()
        .and_then(Path::file_name)
        .unwrap_or(p.name())
        .to_string_lossy()
        .trim_end_matches(" (deleted)")
        .to_string()
}

fn describe(port: u16, p: &Process, mine: bool, home: Option<&Path>) -> PortRow {
    let program = program(p);
    let args: Vec<String> = p
        .cmd()
        .iter()
        .take(12)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let project = p.cwd().and_then(|d| project_folder(d, home));
    let kind = if !mine || p.pid().as_u32() == std::process::id() {
        Kind::System
    } else {
        classify(&program, p.exe(), &args, project.as_deref())
    };
    let folder = project.filter(|_| kind == Kind::Project);
    PortRow {
        id: token(p),
        port,
        kind,
        name: folder
            .as_deref()
            .and_then(Path::file_name)
            .map_or_else(|| program.clone(), |n| n.to_string_lossy().into_owned()),
        program,
        folder: folder.map(|f| f.to_string_lossy().into_owned()),
        command: args.join(" ").chars().take(300).collect(),
        user: String::new(),
        pids: vec![p.pid().as_u32()],
        network: false,
        container: None,
    }
}

const PROJECT_MARKERS: &[&str] = &[
    "package.json",
    "deno.json",
    "Cargo.toml",
    "pyproject.toml",
    "requirements.txt",
    "manage.py",
    "go.mod",
    "composer.json",
    "Gemfile",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    ".git",
];

/// The nearest folder at or above `dir` that looks like a project. The home
/// folder itself is not one, even if it holds a stray package.json.
fn project_folder(dir: &Path, home: Option<&Path>) -> Option<PathBuf> {
    dir.ancestors()
        .take_while(|d| Some(*d) != home && d.parent().is_some())
        .find(|d| PROJECT_MARKERS.iter().any(|m| d.join(m).exists()))
        .map(Path::to_path_buf)
}

/// Programs that run other people's code, and databases one starts by hand.
const DEV_PROGRAMS: &[&str] = &[
    "node",
    "nodejs",
    "bun",
    "deno",
    "python",
    "pythonw",
    "pypy",
    "ruby",
    "php",
    "java",
    "dotnet",
    "hugo",
    "workerd",
    "esbuild",
    "mongod",
    "mysqld",
    "mariadbd",
    "postgres",
    "redis-server",
];

/// Parts of a path that belong to an editor and its extensions, which use the
/// same runtimes as projects do.
const EDITOR_PARTS: &[&str] = &[
    "/.vscode",
    "/.cursor",
    "/.windsurf",
    "/jetbrains",
    "/microsoft vs code",
    "/code/",
];

/// Folders with programs that keep the desktop session running.
const SESSION_DIRS: &[&str] = &[
    "/usr/libexec/",
    "/usr/sbin/",
    "/sbin/",
    "/lib/systemd/",
    "/usr/lib/systemd/",
];

/// What a program of this user is.
fn classify(program: &str, exe: Option<&Path>, args: &[String], project: Option<&Path>) -> Kind {
    // One spelling for both systems.
    let plain = |text: &str| text.replace('\\', "/").to_lowercase();
    let path = exe.map(|e| plain(&e.to_string_lossy()));
    if cfg!(windows) {
        let windows = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        // Windows hides the path of its own protected programs.
        if path
            .as_ref()
            .is_none_or(|p| p.starts_with(&format!("{}/", plain(&windows))))
        {
            return Kind::System;
        }
    }
    let path = path.unwrap_or_default();
    if SESSION_DIRS.iter().any(|d| path.starts_with(d)) {
        return Kind::System;
    }
    let script = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with('-'))
        .map(|a| plain(a))
        .unwrap_or_default();
    if EDITOR_PARTS.iter().any(|e| path.contains(e) || script.contains(e)) {
        return Kind::App;
    }
    let stem = program.to_lowercase();
    let stem = stem
        .trim_end_matches(".exe")
        .trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let dev = DEV_PROGRAMS.contains(&stem);
    // An installed app that happens to be written in Python, for example.
    let installed = ["/usr/", "/opt/", "/snap/"].iter().any(|d| script.starts_with(d));
    // `go run` and similar tools build the program into a temporary folder.
    let built = |project: &Path| exe.is_some_and(|e| e.starts_with(project) || e.starts_with(std::env::temp_dir()));
    match project {
        Some(folder) if dev || built(folder) => Kind::Project,
        None if dev && !installed => Kind::Project,
        _ => Kind::App,
    }
}

/// Programs that hold a port on behalf of a container.
fn is_forwarder(program: &str) -> bool {
    let name = program.to_lowercase();
    ["docker", "rootlesskit", "wslrelay"].iter().any(|f| name.contains(f))
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawContainer {
    #[serde(rename = "ID")]
    id: String,
    names: String,
    image: String,
    #[serde(default)]
    ports: String,
    #[serde(default)]
    labels: String,
}

/// Running containers with published ports; none if Docker cannot be used.
fn containers() -> Vec<Published> {
    let Some(docker) = runner::find_tool("docker") else {
        return vec![];
    };
    let args = ["ps", "--no-trunc", "--format", "{{json .}}"];
    match query::run(&docker.to_string_lossy(), &args, Duration::from_secs(5)) {
        Ok(out) if out.success => published(&out.stdout),
        _ => vec![],
    }
}

fn published(rows: &str) -> Vec<Published> {
    rows.lines()
        .filter_map(|l| serde_json::from_str::<RawContainer>(l).ok())
        .flat_map(|c| {
            let project = crate::docker::label(&c.labels, "com.docker.compose.project");
            // 127.0.0.1:3000-3001->3000-3001/tcp, [::]:80->80/tcp, 5432/tcp
            c.ports
                .split(", ")
                .filter_map(|p| {
                    let (host, inside) = p.split_once("->")?;
                    if !inside.ends_with("/tcp") {
                        return None;
                    }
                    let (_, range) = host.rsplit_once(':')?;
                    let (first, last) = range.split_once('-').unwrap_or((range, range));
                    Some(Published {
                        ports: first.parse().ok()?..=last.parse().ok()?,
                        id: c.id.clone(),
                        name: c.names.clone(),
                        project: project.clone(),
                        image: c.image.clone(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(unix)]
fn sockets() -> Result<Vec<Socket>, String> {
    let read = |file: &str| std::fs::read_to_string(file).map_err(|e| format!("cannot read {file}: {e}"));
    let mut found = parse_proc(&read("/proc/net/tcp")?);
    // Missing when IPv6 is off.
    found.extend(parse_proc(&read("/proc/net/tcp6").unwrap_or_default()));
    let wanted: HashSet<u64> = found.iter().map(|(_, inode)| *inode).collect();
    let owners = socket_owners(&wanted);
    Ok(found
        .into_iter()
        .flat_map(|(socket, inode)| {
            let pids = match owners.get(&inode) {
                Some(pids) => pids.iter().map(|p| Some(*p)).collect(),
                None => vec![None],
            };
            pids.into_iter().map(move |pid| Socket { pid, ..socket.clone() })
        })
        .collect())
}

/// Listening sockets in /proc/net/tcp and tcp6, with their inodes.
#[cfg(unix)]
fn parse_proc(table: &str) -> Vec<(Socket, u64)> {
    const LISTEN: &str = "0A";
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if *fields.get(3)? != LISTEN {
                return None;
            }
            let (ip, port) = fields[1].split_once(':')?;
            let socket = Socket {
                port: u16::from_str_radix(port, 16).ok()?,
                ip: parse_hex_ip(ip)?,
                pid: None,
                uid: fields.get(7)?.parse().ok(),
            };
            Some((socket, fields.get(9)?.parse().ok()?))
        })
        .collect()
}

/// The kernel prints addresses as 32-bit words in the byte order of the machine.
#[cfg(unix)]
fn parse_hex_ip(hex: &str) -> Option<IpAddr> {
    let bytes: Vec<u8> = (0..hex.len() / 8)
        .map(|i| u32::from_str_radix(hex.get(i * 8..i * 8 + 8)?, 16).ok())
        .collect::<Option<Vec<u32>>>()?
        .into_iter()
        .flat_map(u32::to_ne_bytes)
        .collect();
    match bytes.len() {
        4 => Some(IpAddr::from(<[u8; 4]>::try_from(bytes).ok()?)),
        16 => Some(IpAddr::from(<[u8; 16]>::try_from(bytes).ok()?)),
        _ => None,
    }
}

/// Which processes hold these sockets. Only the user's own can be seen.
#[cfg(unix)]
fn socket_owners(wanted: &HashSet<u64>) -> HashMap<u64, Vec<u32>> {
    let mut owners: HashMap<u64, Vec<u32>> = HashMap::new();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        for fd in std::fs::read_dir(entry.path().join("fd"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let Ok(target) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let inode = target
                .to_str()
                .and_then(|t| t.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok());
            if let Some(inode) = inode.filter(|i| wanted.contains(i)) {
                let pids = owners.entry(inode).or_default();
                if !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
    }
    owners
}

#[cfg(windows)]
fn sockets() -> Result<Vec<Socket>, String> {
    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    let mut found = parse_table(&tcp_table(AF_INET)?, false);
    // Missing when IPv6 is off.
    found.extend(parse_table(&tcp_table(AF_INET6).unwrap_or_default(), true));
    Ok(found)
}

/// The listening sockets of one address family, as Windows lays them out.
#[cfg(windows)]
fn tcp_table(family: u32) -> Result<Vec<u32>, String> {
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
    use windows::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, TCP_TABLE_OWNER_PID_LISTENER};
    let mut table = vec![0u32; 1024];
    // The table can grow between two calls.
    for _ in 0..5 {
        let mut size = (table.len() * 4) as u32;
        // SAFETY: `size` is the size of the buffer in bytes, and Windows writes no more than that.
        let code = unsafe {
            GetExtendedTcpTable(
                Some(table.as_mut_ptr().cast()),
                &mut size,
                false,
                family,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if code == NO_ERROR.0 {
            return Ok(table);
        }
        if code != ERROR_INSUFFICIENT_BUFFER.0 {
            return Err(format!("Windows could not list the ports (error {code})."));
        }
        table.resize(size as usize / 4 + 256, 0);
    }
    Err("The list of ports keeps changing. Try again.".into())
}

/// A count, followed by MIB_TCPROW_OWNER_PID or MIB_TCP6ROW_OWNER_PID rows, which
/// consist of 32-bit fields. Addresses and ports are in network byte order.
#[cfg(any(windows, test))]
fn parse_table(table: &[u32], v6: bool) -> Vec<Socket> {
    let Some((count, rows)) = table.split_first() else {
        return vec![];
    };
    let port = |field: u32| {
        let bytes = field.to_ne_bytes();
        u16::from_be_bytes([bytes[0], bytes[1]])
    };
    rows.chunks_exact(if v6 { 14 } else { 6 })
        .take(*count as usize)
        .map(|r| {
            let (ip, port, pid) = if v6 {
                let mut ip = [0; 16];
                for (to, field) in ip.chunks_exact_mut(4).zip(r) {
                    to.copy_from_slice(&field.to_ne_bytes());
                }
                (IpAddr::from(ip), port(r[5]), r[13])
            } else {
                (IpAddr::from(r[1].to_ne_bytes()), port(r[2]), r[5])
            };
            Socket {
                port,
                ip,
                pid: Some(pid),
                uid: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::process::{Child, Command, Stdio};

    #[cfg(unix)]
    #[test]
    fn reads_the_kernel_table() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
            0: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 257244 1 0 100 0 0 10 0\n\
            1: 0100007F:0BB8 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0 257245 1 0 100 0 0 10 0\n";
        let found = parse_proc(table);
        assert_eq!(found.len(), 1, "only listening sockets count");
        let (socket, inode) = &found[0];
        assert_eq!((socket.port, socket.uid, *inode), (3000, Some(1000), 257244));
        assert!(socket.ip.is_loopback());
        assert_eq!(parse_hex_ip("00000000000000000000000001000000"), "::1".parse().ok());
    }

    #[test]
    fn reads_the_windows_table() {
        let word = |b: [u8; 4]| u32::from_ne_bytes(b);
        let (listen, port) = (2, word([0x0b, 0xb8, 0, 0]));
        // One row, then leftovers of the buffer.
        let v4 = [1, listen, word([127, 0, 0, 1]), port, 0, 0, 8812, 9, 9, 9, 9, 9, 9];
        let found = parse_table(&v4, false);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].port, found[0].pid), (3000, Some(8812)));
        assert_eq!(found[0].ip, IpAddr::from([127, 0, 0, 1]));

        let v6 = [1, 0, 0, 0, word([0, 0, 0, 1]), 0, port, 0, 0, 0, 0, 0, 0, listen, 1204];
        // Local address (4), scope, port, remote address (4), scope, port, state, PID.
        let found = parse_table(&v6, true);
        assert_eq!((found[0].port, found[0].pid), (3000, Some(1204)));
        assert!(found[0].ip.is_loopback());
        assert!(parse_table(&[], true).is_empty());
    }

    #[test]
    fn reads_published_ports() {
        let row = r#"{"ID":"abc","Names":"shop-db","Image":"postgres:17","Ports":"0.0.0.0:5432->5432/tcp, [::]:5432->5432/tcp, 127.0.0.1:3000-3002->3000-3002/tcp, 0.0.0.0:53->53/udp, 9000/tcp","Labels":"com.docker.compose.project=shop"}"#;
        let found = published(row);
        let ranges: Vec<_> = found.iter().map(|p| p.ports.clone()).collect();
        assert_eq!(ranges, [5432..=5432, 5432..=5432, 3000..=3002]);
        assert_eq!(found[0].project.as_deref(), Some("shop"));
    }

    #[cfg(unix)]
    #[test]
    fn tells_projects_from_apps_and_the_system() {
        let kind = |exe: &str, script: &str, project: Option<&str>| {
            let program = exe.rsplit('/').next().unwrap();
            let args = [exe.to_string(), script.to_string()];
            classify(program, Some(Path::new(exe)), &args, project.map(Path::new))
        };
        let shop = Some("/home/me/shop");
        assert_eq!(
            kind("/usr/bin/node", "/home/me/shop/node_modules/.bin/vite", shop),
            Kind::Project
        );
        assert_eq!(kind("/usr/bin/python3.12", "-m", None), Kind::Project);
        assert_eq!(kind("/home/me/shop/target/debug/api", "", shop), Kind::Project);
        assert_eq!(kind("/tmp/go-build1/exe/main", "", shop), Kind::Project);
        assert_eq!(kind("/usr/bin/python3", "/usr/bin/some-applet", None), Kind::App);
        assert_eq!(
            kind("/usr/bin/node", "/home/me/.vscode/extensions/x/server.js", shop),
            Kind::App
        );
        assert_eq!(kind("/usr/share/code/code", "--type=utility", None), Kind::App);
        assert_eq!(kind("/usr/libexec/gnome-remote-desktop-daemon", "", None), Kind::System);
    }

    #[test]
    fn home_is_not_a_project() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("package.json"), "{}").unwrap();
        let source = home.path().join("shop/src");
        std::fs::create_dir_all(&source).unwrap();
        assert_eq!(project_folder(&source, Some(home.path())), None);
        std::fs::write(home.path().join("shop/package.json"), "{}").unwrap();
        assert_eq!(
            project_folder(&source, Some(home.path())),
            Some(home.path().join("shop"))
        );
    }

    const HOLD: &str = "KLEANSYS_TEST_HOLD_PORT";

    /// Not a test: the program that the test below starts and stops.
    #[test]
    fn hold_a_port() {
        if let Ok(port) = std::env::var(HOLD) {
            let _listener = TcpListener::bind(("127.0.0.1", port.parse().unwrap())).unwrap();
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    struct Server(Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn finds_and_stops_a_project() {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let turn = crate::safety::starting_programs();
        let server = Server(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "ports::tests::hold_a_port"])
                .env(HOLD, port.to_string())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        drop(turn);
        let started = Instant::now();
        let row = loop {
            if let Some(row) = list().unwrap().into_iter().find(|r| r.port == port) {
                break row;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "the port never showed up");
            std::thread::sleep(Duration::from_millis(100));
        };
        assert_eq!(row.pids, [server.0.id()]);
        assert_eq!(row.kind, Kind::Project, "{row:?}");
        assert!(!row.network);

        assert!(find(port, "p1.1;").is_err(), "another program must not be stopped");
        assert_eq!(find(port, &row.id).unwrap().map(|r| r.id), Some(row.id.clone()));
        // The child stays a zombie until it is waited for, but its port is free.
        assert_eq!(stop(&row, false).unwrap(), Outcome::Freed);
        assert!(find(port, &row.id).unwrap().is_none());
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
    }
}
