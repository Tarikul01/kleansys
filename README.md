<div align="center">

<img src="src-tauri/icons/icon.svg" width="112" alt="KleanSys logo">

# KleanSys

**See what fills your disk. Choose exactly what goes.**

A system monitor and cleaner for Windows, Ubuntu and Debian that deletes nothing until you confirm.

[![License: MIT](https://img.shields.io/badge/license-MIT-2fb8a0)](LICENSE)
[![Total downloads](https://img.shields.io/github/downloads/Tarikul01/kleansys/total?label=downloads&color=2fb8a0)](https://github.com/Tarikul01/kleansys/releases)
![Version 0.7.0](https://img.shields.io/badge/version-0.7.0-2fb8a0)
![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4)
![Ubuntu 22.04+](https://img.shields.io/badge/Ubuntu-22.04%2B-E95420?logo=ubuntu&logoColor=white)
![Debian 12+](https://img.shields.io/badge/Debian-12%2B-A81D33?logo=debian&logoColor=white)
![Built with Rust](https://img.shields.io/badge/Rust-333?logo=rust&logoColor=white)
![Built with Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)

[Download](#download) · [Installation](#installation) · [User guide](#user-guide) · [Safety](#safety) · [FAQ](#faq) · [Contributing](#contributing)

## Download

| Ubuntu / Debian | Windows |
| :---: | :---: |
| **[⬇ Download for Ubuntu](https://github.com/Tarikul01/kleansys/releases/latest/download/KleanSys-Ubuntu.deb)** | **[⬇ Download for Windows](https://github.com/Tarikul01/kleansys/releases/latest/download/KleanSys-Windows-Setup.exe)** |
| ![Ubuntu downloads](https://img.shields.io/github/downloads/Tarikul01/kleansys/KleanSys-Ubuntu.deb?displayAssetName=false&label=downloads&color=E95420) | ![Windows downloads](https://img.shields.io/github/downloads/Tarikul01/kleansys/KleanSys-Windows-Setup.exe?displayAssetName=false&label=downloads&color=0078D4) |
| Ubuntu 22.04+, Debian 12+ (64-bit) | Windows 10 and 11 (64-bit) |
| `KleanSys-Ubuntu.deb` | `KleanSys-Windows-Setup.exe` |
| [How to install](#ubuntu-and-debian) | [How to install](#windows) |
| [`ubuntu` branch](https://github.com/Tarikul01/kleansys/tree/ubuntu) | [`windows` branch](https://github.com/Tarikul01/kleansys/tree/windows) |

<img src="docs/images/dashboard.png" width="850" alt="KleanSys dashboard with CPU, memory, swap and disk gauges">

</div>

## About

Caches, old packages, logs and forgotten Docker images quietly fill a disk. Clearing them by hand means
remembering a dozen places and commands, and one wrong path can cost you real data.

KleanSys puts that work in one window. It scans your system, shows what each item is and how much space
it takes, and lets you pick, down to a single log file or one part of a browser cache. The app runs as
your normal user and asks for administrator rights only when an action needs them.

## Features

- 📊 **Live dashboard:** CPU per thread, memory, swap, disks, network, disk activity and temperatures.
- 🧹 **System cleaner:** Trash, logs, temporary files, crash reports, and app and browser caches. On Linux also
  package leftovers, old kernels and snaps; on Windows also Windows Update files.
- 📦 **Installed apps:** see the disk, memory and CPU each app uses, and uninstall it together with its settings, caches and data.
- 🚀 **Speed up (Windows):** startup apps, power plan, visual effects, drive optimization and Windows repair.
- 🐳 **Docker cleanup:** one button for what is safe to remove, and a plain explanation of everything else.
- 🛠️ **Developer caches:** npm, pnpm, Yarn, pip, uv, Poetry, Cargo, Go, NuGet, Gradle, VS Code and JetBrains.
- ⚙️ **Processes and services:** end processes, control system services and choose what starts when you log in.
- 🔌 **Ports:** see which project, container or app uses a port such as 3000, and free it with one click.
- 🔍 **Duplicate finder:** exact copies and files over 500 MB, moved to Trash.
- 💻 **Nothing hidden:** a terminal drawer shows the output of cleanup commands as they run.

## Installation

KleanSys runs on 64-bit PCs (amd64). Get the file for your system from the [download table](#download).

### Windows

1. **Download** `KleanSys-Windows-Setup.exe` and open it.
2. If Windows shows **"Windows protected your PC"**, click **More info**, then **Run anyway**. It appears
   because the installer is not signed with a paid certificate yet. Run it only if you downloaded it from
   this page.
3. Click **Yes** when Windows asks for permission, then follow the installer.
4. **Start** KleanSys from the Start menu.

Do not use "Run as administrator". KleanSys asks for permission when it needs it.

To **update**, download and run the new installer. To **uninstall**, open **Settings > Apps > Installed apps**.

### Ubuntu and Debian

**1. Download** [`KleanSys-Ubuntu.deb`](https://github.com/Tarikul01/kleansys/releases/latest/download/KleanSys-Ubuntu.deb).

**2. Install it.** Go to the folder that holds the downloaded file, usually `Downloads`:

```sh
cd ~/Downloads
sudo apt install ./KleanSys-Ubuntu.deb
```

`Unsupported file` means the package is not in the current folder. Run `ls *.deb` to check.

**3. Start it** from your applications menu, or run:

```sh
kleansys
```

Do not start KleanSys with `sudo`. It asks for your password when it needs it.

To **update**, download the new package and install it the same way. Delete the old file first, or your
browser saves the new one under another name.

<details>
<summary><b>Run the AppImage without installing</b></summary>

Download [`KleanSys-Ubuntu.AppImage`](https://github.com/Tarikul01/kleansys/releases/latest/download/KleanSys-Ubuntu.AppImage), then:

```sh
cd ~/Downloads
chmod +x KleanSys-Ubuntu.AppImage
./KleanSys-Ubuntu.AppImage
```

If it reports that FUSE is missing, add `--appimage-extract-and-run`. The AppImage may ask for your
password once per action instead of once per cleanup.

</details>

<details>
<summary><b>Check your download</b></summary>

Download [`SHA256SUMS`](https://github.com/Tarikul01/kleansys/releases/latest/download/SHA256SUMS) into the same folder, then:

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

For the Windows installer, run `scripts/windows-build.sh` instead. It also works on Linux, and writes the
installer to `src-tauri/target/x86_64-pc-windows-gnu/release/bundle/nsis/`.

<details>
<summary><b>Build without Docker</b></summary>

Install Node.js, Rust and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), then:

```sh
npm ci
npm run tauri build
```

The packages are written to `src-tauri/target/release/bundle/`.

</details>

### Uninstall on Linux

```sh
sudo apt remove kleansys
```

## User guide

One section per screen, in the order of the menu on the left. The screens are the same on Windows and Linux,
except that **Speed up** is only on Windows. Most pictures show Linux.

| I want to… | Open |
| --- | --- |
| See why my computer is slow or hot | [Dashboard](#1-dashboard) |
| Free disk space | [System cleaner](#2-system-cleaner) |
| Remove an app and everything it saved | [Installed apps](#3-installed-apps) |
| Shrink Docker | [Docker](#4-docker) |
| Clear npm, pip, Cargo or VS Code caches | [Developer caches](#5-developer-caches) |
| Make Windows faster | [Speed up](#6-speed-up-windows) |
| Stop a frozen app, or speed up login | [Processes and services](#7-processes-and-services) |
| Fix "port 3000 is already in use" | [Ports](#8-ports) |
| Find copies of the same photo or video | [Duplicate files](#9-duplicate-files) |

### 1. Dashboard

<img src="docs/images/dashboard.png" width="850" alt="Dashboard with gauges, the installed apps card, CPU threads and network and disk charts">

**Use it when** the computer feels slow, hot or full, and you want to know why.

- The gauges show how much of the processor, memory, swap and disk is in use. They turn amber, then red,
  when one is nearly full.
- Click **Installed apps** to see what each app takes.
- Scroll down for network and disk activity, temperatures and details about your system.

### 2. System cleaner

<img src="docs/images/cleaner-charts.png" width="850" alt="System cleaner charts of space by category, largest items and the selected share">

**Use it when** the disk is filling up.

1. Click **Scan**. Scanning changes nothing.
2. Click **Select recommended** to tick only low-risk items, or tick items yourself.
3. Click **Clean selected**, check the list and confirm.

Recommended items are caches that are rebuilt or downloaded again, superseded snap revisions, old logs and
crash reports. Items marked **Review first** or **May hold personal data** are never ticked for you.

To **empty the Trash** (the Recycle Bin on Windows), tick it at the top of the list. It is never ticked for you,
because emptied files cannot be restored.

To clean only part of an item, open its **parts**. Here only the compiled scripts and crash logs of
Brave are selected:

<img src="docs/images/cleaner.png" width="850" alt="System cleaner with only the compiled scripts and crash logs of Brave selected">

<details>
<summary><b>What you can choose separately</b></summary>

| Item | What you can choose separately |
| --- | --- |
| Browser caches | Web pages, compiled scripts, graphics cache, crash logs |
| VS Code, JetBrains, npm, Poetry, Cargo | Each cache or log folder |
| App caches in `~/.cache` | Each app |
| Trash or Recycle Bin, temporary files, broken links | Each entry |
| Rotated logs, current logs, crash reports | Each file |
| Residual package configs | Each package |
| Old kernels and snap revisions | Each version |

A few items are all or nothing, because one command removes them or their files depend on each other:
the APT cache, orphaned packages, the systemd journal, unused Flatpak runtimes, the pnpm store, and the
uv and Go build caches.

</details>

<details>
<summary><b>What it cleans on Windows</b></summary>

<img src="docs/images/cleaner-windows.png" width="850" alt="System cleaner on Windows with the Recycle Bin ticked">

| Group | What it holds |
| --- | --- |
| Recycle Bin | Files you deleted, on every drive |
| Windows & updates | Downloaded update files, Windows temporary files, crash dumps, error reports and setup logs |
| Logs & temporary files | Application, System and Setup event logs, and your temporary files |
| Application caches | Caches of apps such as Teams, Discord and Spotify, Store apps, and thumbnails |
| Privacy & browsers | Browser caches and the list of recent files |

The Security event log is never cleared. To remove a previous version of Windows, use
**Speed up > More in Windows Settings**, because Windows has to do that itself.

</details>

### 3. Installed apps

<img src="docs/images/apps.png" width="850" alt="Installed apps with totals, a chart of what takes the space, and uninstall buttons">

**Use it when** you want to know which apps take the most space or memory, or to remove one completely.

1. Find the app. Click a column heading to sort, or search by name.
2. Click **Uninstall** next to it. Close the app first if it is running.
3. Check what goes: the app, packages that depend on it, and its files in your home folder. Untick any
   files you want to keep.
4. Confirm. Ticked files are deleted permanently, including saved logins and history.

It covers APT, Snap and Flatpak apps, and on Windows both desktop and Microsoft Store apps. For a Windows
desktop app, its own uninstaller opens; finish it, and KleanSys then deletes the ticked files. Files are matched by the app's own name, so an app that stores data
under a different name may leave something behind. System apps that your desktop needs, such as
Settings, Files and System Monitor, are listed separately and cannot be uninstalled. Databases and container
engines are locked too.

### 4. Docker

<img src="docs/images/docker.png" width="850" alt="Docker screen with a chart of the space used, the space that is safe to free, and a clean-up button">

**Use it when** you build or run Docker containers. Docker keeps old files and rarely deletes them by itself.

Click a number at the top, such as **Images** or **App data**, to jump to the section where you can clean it. The
section is outlined for a moment.

Click **Free up** to remove what is safe: temporary build files and old image leftovers. To go further, tick
items in the sections below it.

| Section | Docker's name | Risk | What happens if you remove it |
| --- | --- | --- | --- |
| Temporary build files | Build cache | Safe | The next build takes longer and downloads its packages again |
| Old image leftovers | Dangling images | Safe | Nothing. The newer version stays |
| Containers and their images | Containers | Check first | Running ones are stopped first. Files saved only inside them are lost. App data in volumes stays |
| Images not in use | Unused images | Check first | Docker downloads them again. Images you built must be built again |
| Networks not in use | Unused networks | Check first | Docker Compose creates its networks again. Ones you made by hand must be made again |
| App data not in use | Dangling volumes | Deletes data | The data, often a database, is gone for good |

**Does it affect anything else?** No. It changes only Docker. Your personal files, other apps and your system are not
touched, and running containers are removed only if you tick them.

**To remove one app or a whole project,** use **Containers and their images**. Tick a project to take all its containers and
images, one container to take it and its image, or a single image. Docker cannot delete an image while a container uses
it, so ticking an image also ticks its containers. An image that other containers share is kept unless you tick them too.

### 5. Developer caches

<img src="docs/images/developer.png" width="850" alt="Developer caches with charts and the npm and VS Code caches">

**Use it when** you write code. This is the second tab of **Docker & dev tools**.

It works like the system cleaner: scan, tick, clean. The tools download or build these files again when they
need them, so the next install or build takes longer. Your projects are not touched.

### 6. Speed up (Windows)

<img src="docs/images/speedup.png" width="850" alt="Speed up screen on Windows with startup apps, visual effects, power plan and maintenance">

**Use it when** Windows starts slowly or feels sluggish.

| What | What it does |
| --- | --- |
| Fewer apps at startup | Opens the list of apps that start with Windows. This usually helps the most |
| Clear the DNS cache | Helps when some websites do not load |
| Transparency and animations | Switch them off on a computer with weak graphics |
| Power plan | High performance is faster, but uses more battery |
| Optimize the Windows drive | Trims an SSD or defragments a hard disk |
| Repair Windows files | Replaces damaged Windows files. Takes 10 to 30 minutes |
| Remove replaced Windows parts | Deletes what updates left behind. Often frees several GB |

There is no registry cleaner and no "RAM booster". Neither makes Windows faster, and cleaning the registry can
break programs.

### 7. Processes and services

<img src="docs/images/processes.png" width="850" alt="Process list with CPU and memory use and buttons to end or kill a process">

**Use it when** an app is frozen or uses too much memory.

- **Processes:** click **End** first, which lets the app save its work. Use **Kill** only if it does not respond.
- **System services:** start or stop background services, and choose which start at boot. Leave a service alone
  if you do not know what it does.
- **Startup apps:** switch off apps you do not need when you log in.

<img src="docs/images/startup.png" width="850" alt="Startup apps with a switch for each app">

### 8. Ports

<img src="docs/images/ports.png" width="850" alt="Ports grouped into projects, Docker containers, other apps and locked system ports">

**Use it when** a project does not start because its port is already in use.

1. Type the port, such as `3000`, in the search box. KleanSys shows what uses it, or tells you that it is free.
2. Click **Stop** and confirm. If the program does not react, KleanSys offers to force it.

| Group | What it holds | Can you stop it? |
| --- | --- | --- |
| Your projects | Development servers, with the project folder | Yes. Your files stay as they are |
| Docker containers | Containers with a published port | Yes. The container and its data stay |
| Other apps | Apps you opened, such as a code editor | Yes, after a warning. The app may close |
| System ports | Programs of the system and of other users | No, they are locked |

- **It is in use again right away:** a tool such as PM2 or nodemon started it again. Stop that tool instead.
- **Your database is under System ports:** it was installed as a service. Stop it in
  [Processes and services](#7-processes-and-services).
- The list holds TCP ports that wait for connections, which are the ones that cause this error.

### 9. Duplicate files

<img src="docs/images/duplicates.png" width="850" alt="Duplicate files view with three identical files">

**Use it when** you have several copies of the same photos, videos or downloads.

1. Click **Add folder** to choose where to look, then **Find files**.
2. Tick the copies to remove, or click **Select all but oldest**. One copy always stays.
3. Click **Move to Trash**. Empty the Trash in System cleaner to free the space.

The **Large files** tab lists files over 500 MB.

## Safety

A cleaner is only useful if you can trust it.

- **You see it first.** Only what was scanned and ticked can be removed.
- **It does not run as administrator.** A small separate process does that work after you allow it, through
  Polkit on Linux and User Account Control on Windows. It accepts a fixed list of actions, never commands,
  and checks each one itself.
- **Your browser data stays.** Cleaning never touches logins, history, bookmarks or cookies. Only
  uninstalling the browser with its files removes them.
- **Your system still starts.** On Linux the running kernel and one fallback are always kept. Services that
  Windows needs cannot be stopped.
- **Your databases stay.** Leftover configs of database packages are skipped, and Docker volumes are
  removed only after you type `DELETE`.
- **Deletions cannot wander.** Every path is checked just before removal, including through symlinks.
- **One copy always remains** when you remove duplicates.

Duplicates, large files and leftover Flatpak data go to Trash or the Recycle Bin. **Everything else is deleted permanently**,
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
<summary><b>Why does it ask for my password or permission?</b></summary>

Packages, system logs and services belong to the system. Items that need administrator rights show a lock icon.

</details>

<details>
<summary><b>How much memory does it use?</b></summary>

On Linux about 210 MB, and under 1% of one CPU core on the dashboard. Most of the memory is WebKitGTK, the web view it
is built on. Process lists that show more count shared libraries again for each process.

</details>

<details>
<summary><b>The interface feels slow on Linux. What can I do?</b></summary>

GPU compositing is off by default to save memory. Turn it on with
`WEBKIT_DISABLE_COMPOSITING_MODE=0 kleansys`.

</details>

<details>
<summary><b>Windows says the installer is from an unknown publisher. Is it safe?</b></summary>

Windows says this about every installer without a paid signing certificate. To be sure your copy is genuine, compare
its checksum with `SHA256SUMS` from the same release:

```powershell
Get-FileHash .\KleanSys-Windows-Setup.exe
```

</details>

<details>
<summary><b>Does it work on Fedora or Arch?</b></summary>

No. Package cleaning relies on APT and dpkg, and KleanSys is tested only on Ubuntu and Debian.

</details>

## Project status

KleanSys is at version 0.7.0. The Windows version is new. It passes its tests and
a trial run on Windows Server 2025, but has not been tried on Windows 10 or 11 yet. The main features work, but some removals, such as old kernels, snaps and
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
