# KleanSys

A system monitor and cleaner for Ubuntu and Debian. It shows what is using your disk, lets you choose
exactly what to remove, and deletes nothing until you confirm.

Built with Rust, Tauri v2 and React.

![System cleaner with individual parts of the Brave cache selected](docs/images/cleaner.png)

## Features

| View | What you can do |
| --- | --- |
| **Dashboard** | Watch CPU (total and per thread), memory, swap, disks, network and disk throughput, and temperatures |
| **System cleaner** | Remove package leftovers, old kernels and snaps, logs, crash reports, temporary files, Trash and browser caches |
| **Docker & dev tools** | Remove Docker containers, images, volumes, networks and build cache; clean npm, pnpm, Yarn, pip, uv, Poetry, Cargo, Go, VS Code and JetBrains caches |
| **Processes & services** | End processes, control systemd services and choose which apps start at login |
| **Duplicate files** | Find exact duplicates and files over 500 MB, and move them to Trash |

A terminal drawer at the bottom shows the output of every cleanup command as it runs.

## Install

KleanSys needs a 64-bit PC (amd64) with Ubuntu 22.04 or later, or Debian 12 or later.

There are no published downloads yet, so [build the package](#build-from-source) first. Then run this
from the project folder:

```sh
sudo apt install ./src-tauri/target/release/bundle/deb/kleansys_0.1.0_amd64.deb
```

Open **KleanSys** from the applications menu, or run `kleansys`. Do not start it with `sudo`: it asks
for your password when an action needs it.

To uninstall, run `sudo apt remove kleansys`.

<details>
<summary>Use the AppImage instead</summary>

```sh
./src-tauri/target/release/bundle/appimage/kleansys_0.1.0_amd64.AppImage
```

If it reports that FUSE is missing, add `--appimage-extract-and-run`. The AppImage cannot install the
Polkit policy, so it may ask for your password once per action instead of once per cleanup.

</details>

## Clean your system

1. Open **System cleaner** and click **Scan**. Scanning changes nothing.
2. Tick what you want to remove:
   - the box next to a **section** selects everything in it;
   - the box next to an **item** selects the whole item;
   - **parts** on the right opens an item, so you can tick only some of it.
3. Click **Clean selected**, check the list and confirm.

**Select recommended** ticks only data that is rebuilt or downloaded again automatically, plus old snap
revisions, rotated logs and crash reports. Items marked **Review first** or **May hold personal data**
are never ticked for you.

### What you can choose separately

| Item | Parts |
| --- | --- |
| Browser caches | Web page cache, compiled scripts and other cache folders, graphics cache, crash logs |
| VS Code, JetBrains, npm, Poetry, Cargo | Each cache or log folder |
| Trash, temporary files, broken links | Each entry |
| Rotated logs, crash reports | Each file |
| Residual package configs | Each package |
| Old kernels, old snap revisions | Listed as separate items |

Some items can only be cleaned whole, because one system command removes them or their files depend on
each other: the APT cache, orphaned packages, the systemd journal, unused Flatpak runtimes, the pnpm
store, and the uv and Go build caches. Lists longer than 200 entries end in one combined part.

A browser or editor must be closed before its cache can be cleaned. Close it, then scan again.

## Safety

- **The app runs as you.** Work that needs root goes to a small separate helper through Polkit. The
  helper accepts a fixed list of actions, never commands, and checks each one itself.
- **Only what was scanned can be cleaned.** The interface never sends file paths, and each scan can be
  used once.
- **Deletions stay in their own folder**, even through symlinks, and that folder must be in your home
  or `/tmp`. Mounted filesystems are refused.
- **The running kernel and one fallback are always kept.** A kernel removal is simulated first, and
  refused if APT would touch anything else.
- **Browser logins, history, bookmarks and cookies are kept.**
- **Residual configs of databases and container engines are left out**, because purging them can
  delete their data.
- **Docker volumes** are only removed after you type `DELETE`. Docker objects are never forced.
- **One copy of every duplicate always remains.**

Cleaning is permanent, except for duplicates, large files and leftover Flatpak data, which go to Trash.

## Build from source

### With Docker

You need only Docker. Nothing else is installed on your machine.

```sh
scripts/docker-build.sh
```

### Without Docker

Install Node.js, Rust and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), then:

```sh
npm ci
npm run tauri build
```

Both write the `.deb` and `.AppImage` to `src-tauri/target/release/bundle/`.

## Develop

```sh
npm ci
npm run tauri dev      # live reload; needs the Tauri prerequisites
```

`npm run dev` alone serves only the interface, without the system features.

Run the checks before you commit:

```sh
npm run typecheck
scripts/docker-build.sh bash -c 'cd src-tauri && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace'
```

### Project layout

```
src/                      React interface
  views/                  one file per sidebar entry
  components/             cleaner panel, gauges, charts, terminal drawer
  lib/api.ts              typed wrapper around every backend command
src-tauri/src/            Rust backend, runs as the user
  cleaner.rs              scan and clean engine, system items
  devcache.rs             developer caches
  docker.rs               Docker inspection and removal
  services.rs             processes, systemd, login apps
  duplicates.rs           duplicate and large files
  monitor.rs              dashboard readings
  runner.rs               command execution, feeds the terminal drawer
  privileged.rs           bridge to the root helper
  safety.rs, fsutil.rs    path guards, measuring and deleting
src-tauri/helper/         the only KleanSys code that runs as root
packaging/                Polkit policy, desktop entry, build image
```

- [Architecture](docs/ARCHITECTURE.md): how cleaning and root access work, and how to add an item
- [Requirements and status](docs/REQUIREMENTS.md): what has been tested, and what has not

## Known limits

- **Memory:** KleanSys uses about 160 MB when idle. An empty WebKitGTK window already takes about
  130 MB of that.
- **Graphics:** GPU compositing is off by default to save memory. If the interface feels slow, start it
  with `WEBKIT_DISABLE_COMPOSITING_MODE=0 kleansys`.

## License

MIT
