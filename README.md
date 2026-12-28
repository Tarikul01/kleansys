<div align="center">

<img src="src-tauri/icons/icon.svg" width="112" alt="KleanSys logo">

# KleanSys

**See what fills your Linux disk. Choose exactly what goes.**

A system monitor and cleaner for Ubuntu and Debian that deletes nothing until you confirm.

[![License: MIT](https://img.shields.io/badge/license-MIT-2fb8a0)](LICENSE)
![Version 0.3.0](https://img.shields.io/badge/version-0.3.0-2fb8a0)
![Ubuntu 22.04+](https://img.shields.io/badge/Ubuntu-22.04%2B-E95420?logo=ubuntu&logoColor=white)
![Debian 12+](https://img.shields.io/badge/Debian-12%2B-A81D33?logo=debian&logoColor=white)
![Built with Rust](https://img.shields.io/badge/Rust-333?logo=rust&logoColor=white)
![Built with Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)

[Installation](#installation) · [Usage](#usage) · [Safety](#safety) · [FAQ](#faq) · [Contributing](#contributing)

<img src="docs/images/cleaner.png" width="850" alt="System cleaner with only the compiled scripts and crash logs of Brave selected">

</div>

## About

Caches, old packages, logs and forgotten Docker images quietly fill a Linux disk. Clearing them by hand
means remembering a dozen commands, and one wrong path can cost you real data.

KleanSys puts that work in one window. It scans your system, shows what each item is and how much space
it takes, and lets you pick, down to a single log file or one part of a browser cache. The app runs as
your normal user and asks for your password only when an action needs it.

## Features

- 📊 **Live dashboard:** CPU per thread, memory, swap, disks, network, disk activity and temperatures.
- 🧹 **System cleaner:** package leftovers, old kernels and snaps, logs, crash reports, Trash, and app and browser caches.
- 📦 **Installed apps:** see the disk, memory and CPU each app uses, and uninstall it together with its settings, caches and data.
- 🐳 **Docker cleanup:** stopped containers, unused images, volumes, networks and build cache.
- 🛠️ **Developer caches:** npm, pnpm, Yarn, pip, uv, Poetry, Cargo, Go, VS Code and JetBrains.
- ⚙️ **Processes and services:** end processes, control systemd services and choose what starts at login.
- 🔍 **Duplicate finder:** exact copies and files over 500 MB, moved to Trash.
- 💻 **Nothing hidden:** a terminal drawer shows the output of cleanup commands as they run.

<details>
<summary><b>More screenshots</b></summary>

**Dashboard**

<img src="docs/images/dashboard.png" width="850" alt="Dashboard with CPU, memory, swap and disk gauges">

**Cleaner overview**

<img src="docs/images/cleaner-charts.png" width="850" alt="System cleaner charts of space by category, largest items and the selected share">

**Installed apps**

<img src="docs/images/apps.png" width="850" alt="Installed apps with disk, memory and CPU use and uninstall buttons">

**Developer caches**

<img src="docs/images/developer.png" width="850" alt="Developer caches view listing npm and VS Code">

**Duplicate files**

<img src="docs/images/duplicates.png" width="850" alt="Duplicate files view with three identical files">

</details>

## Installation

KleanSys runs on Ubuntu 22.04 or later and Debian 12 or later, on a 64-bit PC (amd64).

### Install the `.deb` package (recommended)

**1. Download** `kleansys_<version>_amd64.deb` from the
[latest release](https://github.com/Tarikul01/kleansys/releases/latest).

**2. Install it.** Go to the folder that holds the downloaded file, usually `Downloads`:

```sh
cd ~/Downloads
sudo apt install ./kleansys_*_amd64.deb
```

`Unsupported file` means the package is not in the current folder. Run `ls *.deb` to check.

**3. Start it** from your applications menu, or run:

```sh
kleansys
```

Do not start KleanSys with `sudo`. It asks for your password when it needs it.

To **update**, download the new package and install it the same way. Delete the old file first, so that
only one matches the command.

<details>
<summary><b>Run the AppImage without installing</b></summary>

Download the `.AppImage` from the [latest release](https://github.com/Tarikul01/kleansys/releases/latest), then:

```sh
cd ~/Downloads
chmod +x kleansys_*_amd64.AppImage
./kleansys_*_amd64.AppImage
```

If it reports that FUSE is missing, add `--appimage-extract-and-run`. The AppImage may ask for your
password once per action instead of once per cleanup.

</details>

<details>
<summary><b>Check your download</b></summary>

Download `SHA256SUMS` from the same release into the same folder, then:

```sh
sha256sum --check --ignore-missing SHA256SUMS
```

</details>

### Build from source

You need [Git](https://git-scm.com/) and [Docker](https://docs.docker.com/engine/install/). The build runs
inside Docker, so you do not need Rust or Node.js.

```sh
git clone https://github.com/Tarikul01/kleansys.git
cd kleansys
scripts/docker-build.sh
sudo apt install ./src-tauri/target/release/bundle/deb/kleansys_*_amd64.deb
```

<details>
<summary><b>Build without Docker</b></summary>

Install Node.js, Rust and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), then:

```sh
npm ci
npm run tauri build
```

The packages are written to `src-tauri/target/release/bundle/`.

</details>

### Uninstall

```sh
sudo apt remove kleansys
```

## Usage

1. Open **System cleaner** and click **Scan**. Scanning changes nothing.
2. Tick a whole section, a single item, or open **parts** to choose inside an item.
3. Click **Clean selected**, check the list and confirm.

**Select recommended** ticks only low-risk items: caches that are rebuilt or downloaded again, superseded
snap revisions, old logs and crash reports. Items marked **Review first** or **May hold personal data** are
never ticked for you.

| Item | What you can choose separately |
| --- | --- |
| Browser caches | Web pages, compiled scripts, graphics cache, crash logs |
| VS Code, JetBrains, npm, Poetry, Cargo | Each cache or log folder |
| App caches in `~/.cache` | Each app |
| Trash, temporary files, broken links | Each entry |
| Rotated logs, current logs, crash reports | Each file |
| Residual package configs | Each package |
| Old kernels and snap revisions | Each version |

A few items are all or nothing, because one command removes them or their files depend on each other:
the APT cache, orphaned packages, the systemd journal, unused Flatpak runtimes, the pnpm store, and the
uv and Go build caches.

### Uninstall an app completely

1. Open **Installed apps**, or click the app count on the dashboard.
2. Click **Uninstall** next to the app. Close the app first if it is running.
3. Check what goes: the app, packages that depend on it, and its files in your home folder. Untick any
   files you want to keep.
4. Confirm. Ticked files are deleted permanently, including saved logins and history.

It covers APT, Snap and Flatpak apps. Files are matched by the app's own name, so an app that stores data
under a different name may leave something behind. System apps that your desktop needs, such as
Settings, Files and System Monitor, are listed separately and cannot be uninstalled. Databases and container
engines are locked too.

## Safety

A cleaner is only useful if you can trust it.

- **You see it first.** Only what was scanned and ticked can be removed.
- **It does not run as root.** A small separate helper does root work through Polkit. It accepts a fixed
  list of actions, never commands, and checks each one itself.
- **Your browser data stays.** Cleaning never touches logins, history, bookmarks or cookies. Only
  uninstalling the browser with its files removes them.
- **Your system still boots.** The running kernel and one fallback are always kept.
- **Your databases stay.** Leftover configs of database packages are skipped, and Docker volumes are
  removed only after you type `DELETE`.
- **Deletions cannot wander.** Every path is checked just before removal, including through symlinks.
- **One copy always remains** when you remove duplicates.

Duplicates, large files and leftover Flatpak data go to Trash. **Everything else is deleted permanently**,
so check the list before you confirm.

## FAQ

<details>
<summary><b>Why can't I select my browser's cache?</b></summary>

The browser is running, and deleting its cache underneath it can cause errors. Click **Close** next to it,
or close it yourself and click **Scan again**.

</details>

<details>
<summary><b>Why does another cleaner still find something after I cleaned?</b></summary>

- **Caches fill up again.** Browsers and apps write new files as soon as you use them.
- **Some files are left out on purpose:** caches that a running program has open, the desktop's search index
  and input method, APT's lock file, login records and package history. The scan names the app caches it left out.
- **You may have ticked only part of the list.** Scan again to see what is left.

</details>

<details>
<summary><b>Why does it ask for my password?</b></summary>

Packages, system logs and services belong to root. Items that need your password show a lock icon.

</details>

<details>
<summary><b>How much memory does it use?</b></summary>

About 210 MB, and under 1% of one CPU core on the dashboard. Most of the memory is WebKitGTK, the web view it
is built on. Process lists that show more count shared libraries again for each process.

</details>

<details>
<summary><b>The interface feels slow. What can I do?</b></summary>

GPU compositing is off by default to save memory. Turn it on with
`WEBKIT_DISABLE_COMPOSITING_MODE=0 kleansys`.

</details>

<details>
<summary><b>Does it work on Fedora or Arch?</b></summary>

No. Package cleaning relies on APT and dpkg, and KleanSys is tested only on Ubuntu and Debian.

</details>

## Project status

KleanSys is at version 0.3.0. The main features work, but some removals, such as old kernels, snaps and
Flatpak runtimes, have not yet been tested on a real system.
[Requirements and status](docs/REQUIREMENTS.md) lists what has been tested and what has not.

## Contributing

Bug reports, ideas and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) covers setup, checks
and the rules for code that deletes files. [Architecture](docs/ARCHITECTURE.md) explains how it all fits
together.

Found a problem? [Open an issue](https://github.com/Tarikul01/kleansys/issues).

## Built with

[Rust](https://www.rust-lang.org/) · [Tauri](https://tauri.app/) · [React](https://react.dev/) ·
[TypeScript](https://www.typescriptlang.org/) · [Tailwind CSS](https://tailwindcss.com/)

## License

KleanSys is released under the [MIT License](LICENSE).
