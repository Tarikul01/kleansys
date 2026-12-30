# Requirements and status

What KleanSys must do, where each part lives, and how far it has been checked.

- **Tested**: seen working in the running app, or covered by an automated test.
- **Built**: implemented and reviewed, but not yet exercised for real.
- **Open**: missing, or known not to meet the requirement.

## Platform

| # | Requirement | Where | Status |
| --- | --- | --- | --- |
| P1 | Rust and Tauri v2 on native WebKitGTK | `src-tauri/` | Tested |
| P2 | Under 50 MB of memory when idle | `lib.rs` | Open: about 210 MB, see below |
| P3 | Command output streamed live to a terminal drawer | `runner.rs`, `TerminalDrawer.tsx` | Tested |
| P4 | Runs as a normal user; `pkexec` only for root work | `privileged.rs`, `helper/` | Tested through `pkexec` with the installed helper; password prompt and AppImage fallback built |
| P5 | Polkit policy and desktop entry | `packaging/` | Tested (both files validate) |
| P6 | `.deb` and `.AppImage` bundles | `tauri.conf.json` | Tested on Ubuntu 22.04 and Debian 12 |
| P7 | Path traversal and root directory guards | `safety.rs`, `helper/src/sysfiles.rs` | Tested |

## A. Dashboard

| # | Requirement | Where | Status |
| --- | --- | --- | --- |
| A1 | CPU (total and per thread), RAM, swap and disk gauges every 1.5 s | `monitor.rs`, `Dashboard.tsx` | Tested |
| A2 | Network and disk throughput | `monitor.rs`, `RateChart.tsx` | Tested |
| A3 | System summary with CPU and GPU temperatures | `monitor.rs` | Built |

## B. System cleaner

| # | Requirement | Where | Status |
| --- | --- | --- | --- |
| B1 | Dry-run scan with sizes; cleans only selected items | `cleaner.rs`, `CleanerPanel.tsx` | Tested |
| B1a | Choose separate parts of an item, such as only the logs of a browser | `cleaner.rs`, `CleanerPanel.tsx` | Tested (browser, Trash, crash reports, residual configs) |
| B2 | APT cache, orphaned packages, residual configs | `scan.rs`, `helper/src/packages.rs` | Tested |
| B3 | Old kernels, keeping the running one and one fallback | `helper/src/packages.rs` | Selection tested; removal built |
| B4 | Disabled snaps, unused Flatpak runtimes, leftover Flatpak data | `cleaner.rs` | Parsing tested; removal built |
| B5 | Journal, rotated logs, crash reports, `/tmp` | `scan.rs`, `helper/src/sysfiles.rs` | Rotated logs and crash reports tested; journal and `/tmp` removal built |
| B6a | Trash has its own checkbox at the top, shown even when empty | `scan.rs`, `CleanerPanel.tsx` | Tested |
| B6 | Thumbnails, Trash, broken links, recent files | `cleaner.rs` | Tested |
| B7 | Browser caches, skipped while the browser runs | `cleaner.rs`, `fsutil.rs` | Tested (Firefox cleaned, running Chrome skipped) |
| B9 | App caches in `~/.cache`, leaving out those in use | `cleaner.rs` | Tested |
| B10 | Empty current system logs in place | `scan.rs`, `helper/src/sysfiles.rs` | Tested |
| B11 | Close a running browser on request, then scan again | `fsutil.rs`, `CleanerPanel.tsx` | Tested with a stand-in process |
| B8 | Charts of the space by category, the largest items and the selected share | `CleanerCharts.tsx` | Tested |

## C. Docker and developer tools

| # | Requirement | Where | Status |
| --- | --- | --- | --- |
| C1 | Storage chart, with the share that is safe to free | `docker.rs`, `Developer.tsx` | Tested |
| C2 | Containers, running or stopped, by project with their images: remove a project, a container or an image | `docker.rs`, `DockerApps.tsx` | Tested (screen with real container data; the same Docker commands on throwaway containers) |
| C3 | Dangling and unused tagged images listed separately | same | Tested |
| C4 | Unused networks and build cache | same | Tested |
| C4a | One button that removes only build cache and dangling images | `Developer.tsx` | Tested |
| C4b | Plain names, a risk label and the effect of removal for every section | same | Tested |
| C4c | Click a number in the charts to jump to its section, which is outlined | `Donut.tsx`, `Developer.tsx` | Tested |
| C5 | Dangling volumes behind a red confirmation | same | Tested |
| C6 | npm, pnpm, Yarn, pip, uv, Poetry, Cargo, Go, VS Code, JetBrains caches | `devcache.rs` | Tested (npm end to end; pnpm clean-up of old store versions by unit test) |

## D. Processes, services and startup

| # | Requirement | Where | Status |
| --- | --- | --- | --- |
| D1 | Searchable process table with SIGTERM and SIGKILL | `services.rs`, `Services.tsx` | SIGKILL tested; SIGTERM built |
| D2 | systemd services: start, stop, enable, disable | same, `helper/` | Stop, start and disable tested; enable built |
| D3 | Toggle entries in `~/.config/autostart` | same | Tested |
| D4 | List listening TCP ports by project, container, app and system | `ports.rs`, `Ports.tsx` | Tested on Linux; on Windows only under Wine |
| D5 | Free a port: ask first, then force; system ports refused | same | Tested on Linux with Node.js, a container and a program that ignores the request; on Windows only under Wine |

## E. Duplicate and large files

| # | Requirement | Where | Status |
| --- | --- | --- | --- |
| E1 | Size, then 4 KB hash, then full SHA-256, in parallel | `duplicates.rs` | Tested |
| E2 | Files over 500 MB | `duplicates.rs` | Tested |
| E3 | Move to Trash, always keeping one copy | `duplicates.rs` | Tested |

## F. Installed apps

| # | Requirement | Where | Status |
| --- | --- | --- | --- |
| F1 | App count on the dashboard, linking to the list | `Dashboard.tsx`, `apps.rs` | Tested |
| F1a | Totals and charts of the space and memory apps use | `Apps.tsx` | Tested |
| F2 | Disk, home folder, memory and CPU use of each app | `apps.rs`, `Apps.tsx` | Tested for APT apps; Snap and Flatpak use built |
| F3 | Uninstall with settings, caches and data | same, `helper/` | Tested for APT apps; Snap and Flatpak built |
| F4 | Refuse system parts, databases and running apps | `helper/src/packages.rs`, `apps.rs` | Tested |

## G. Windows

"Tested" here means on Windows Server 2025 (GitHub's build machine), with the installed app or an automated test.
That machine runs as administrator, so Windows never showed its permission prompt.

| # | Requirement | Where | Status |
| --- | --- | --- | --- |
| G1 | Installer and uninstaller | `tauri.windows.conf.json` | Tested; installing WebView2 where it is missing is built |
| G2 | Recycle Bin, Windows Update files, temporary files, setup and event logs | `windows/scan.rs`, `helper/src/windows.rs` | Tested |
| G3 | Crash dumps, app caches, thumbnails, browser caches | same | Scan tested; cleaning tested on sample files only |
| G4 | Administrator work through User Account Control | `windows/privileged.rs` | Tested without the prompt |
| G5 | Services; critical ones protected | `windows/services.rs` | Stop, start and refusal tested |
| G6 | Startup apps | same | Tested for the current user; for all users built |
| G7 | Installed desktop and Store apps, with uninstall | `windows/apps.rs` | List tested; uninstall tested with a sample app |
| G8 | Transparency, animations, DNS cache | `windows/tools.rs` | Tested |
| G9 | Power plan, drive optimization, Windows repair, removing replaced parts | same | Built |
| G10 | Trying it on Windows 10 and 11 | | Open |

The first list of installed apps took 45 seconds on that machine, which holds over 60 large developer tools.

## Idle memory (P2)

Version 0.2.0 against 0.1.0, each alone in the same Debian 12 container on the Dashboard. These totals are
not comparable with the older table below, which was measured in a different setup.

| | 0.1.0 | 0.2.0 |
| --- | --- | --- |
| Memory (PSS) | 230 MB | 213 MB |
| CPU, percent of one core | 3.0% | 0.8% |

Turning off WebKit's JavaScript compiler saved about 20 MB. Removing gauge animations and reading sensors
less often cut CPU use. Limiting threads and allocator arenas halved the thread count but saved almost no
memory.

### 0.1.0 against a blank window

Measured on 2026-12-28 in a Debian 12 container, 30 seconds after start on the Dashboard (20 seconds
for the blank window). Figures are proportional set size (PSS), which splits shared libraries fairly
between the processes using them.

| Process | KleanSys | Blank WebKitGTK window |
| --- | --- | --- |
| Main | 62 MB | 55 MB |
| WebKit network | 20 MB | 20 MB |
| WebKit web | 79 MB | 54 MB |
| **Total** | **161 MB** | **129 MB** |

An empty WebKitGTK window already exceeds 50 MB, so the target cannot be met with Tauri on Linux.
KleanSys itself adds about 32 MB. Meeting 50 MB would need a native toolkit instead of a web view.

## Still to check on a real desktop

- The Polkit password dialog. The test container authorised the helper by rule instead.
- Removing old kernels, disabled snaps and Flatpak runtimes.
- Removing Docker images, and pruning networks and build cache.
- Temperature sensors.
