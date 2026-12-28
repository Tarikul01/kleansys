# KleanSys

A system monitor and cleaner for Ubuntu 22.04+ and Debian 12+, built with Rust, Tauri v2 and React.

| View | What it does |
| --- | --- |
| Dashboard | CPU (total and per thread), memory, swap and disk gauges; network and disk throughput; temperatures; system summary |
| System cleaner | APT cache, orphaned packages, residual configs, old kernels, disabled snaps, unused Flatpak data, journal, rotated logs, crash reports, `/tmp`, thumbnails, Trash, recent files, broken links, browser caches |
| Docker & dev tools | Docker storage, containers, images, networks, build cache and volumes; npm, pnpm, Yarn, pip, uv, Poetry, Cargo, Go, VS Code and JetBrains caches |
| Processes & services | End or kill processes, control systemd services, toggle startup apps |
| Duplicate files | Exact duplicates (size, then 4 KB hash, then full SHA-256) and files over 500 MB, moved to Trash |

See [requirements and status](docs/REQUIREMENTS.md) and [architecture](docs/ARCHITECTURE.md).

## Install

```sh
sudo apt install ./src-tauri/target/release/bundle/deb/kleansys_0.1.0_amd64.deb
```

Prefer the `.deb`. The AppImage works too, but it cannot install the Polkit policy, so root actions
run through plain `pkexec` and may ask for your password once per action instead of once per run.

## Build

Without Rust or WebKit headers on your machine (needs Docker):

```sh
scripts/docker-build.sh                                             # .deb and .AppImage
scripts/docker-build.sh bash -c 'cd src-tauri && cargo test --workspace'
```

Natively, with the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) installed:

```sh
npm ci
npm run tauri dev
npm run tauri build
```

Bundles are written to `src-tauri/target/release/bundle/`.

## Layout

```
src/                      React UI
  views/                  one file per sidebar entry
  components/             gauge, rate chart, cleaner panel, terminal drawer
  lib/api.ts              typed wrapper around every backend command
src-tauri/src/
  monitor.rs              telemetry
  cleaner.rs              scan and clean engine, system items
  devcache.rs             developer cache definitions
  docker.rs               Docker inspection and pruning
  services.rs             processes, systemd, autostart
  duplicates.rs           duplicate and large file finder
  runner.rs               command execution, streams output to the terminal drawer
  privileged.rs           pkexec bridge
  safety.rs               path guards for every user-level deletion
  fsutil.rs               disk usage, deletion, running-program detection
src-tauri/helper/         the only code that runs as root
packaging/                Polkit policy, desktop entry, build image
```

## Safety model

- **The app runs as you.** Root work goes to `/usr/lib/kleansys/kleansys-helper` through Polkit. The
  helper accepts a fixed list of typed actions, never commands, and checks each one itself.
- **Only what was scanned can be cleaned.** The UI sends item ids; paths stay in the backend, and
  each scan can be used once.
- **Path guards.** Deletions must stay inside the item's own folder after resolving symlinks, and
  that folder must be in your home or `/tmp`. Mounted filesystems are refused.
- **Kernels.** The running kernel and the newest other one are always kept. If the running kernel
  cannot be matched to a package, no kernel is offered. A purge is simulated first and refused if
  APT would touch anything else.
- **Residual configs** of databases, container engines and similar services are left out, because
  purging them can delete their data.
- **Docker** objects are removed without `--force`. Volumes require typing `DELETE`.
- **Duplicates.** At least one unchanged copy in every group must remain.

## Memory use

The UI has no GPU compositing by default, which more than halves memory use. To turn it back on,
start the app with `WEBKIT_DISABLE_COMPOSITING_MODE=0`.
