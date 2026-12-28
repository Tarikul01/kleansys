# Architecture

```
React UI (WebKitGTK)            unprivileged, knows item ids only
   │  invoke / events
Tauri backend (src-tauri/src)   unprivileged, owns scan results and paths
   │  pkexec, JSON on stdin
kleansys-helper                 root, accepts typed actions only
```

On Windows the web view is WebView2, and the privileged part is the app itself, started again through User
Account Control. See [Windows](#windows).

## Platforms

One codebase serves both systems. `src-tauri/src/lib.rs` picks the files:

| Part | Linux | Windows |
| --- | --- | --- |
| What can be cleaned | `scan.rs` | `windows/scan.rs` |
| Installed apps | `apps.rs` | `windows/apps.rs` |
| Services and startup | `services.rs` | `windows/services.rs` |
| Privileged work | `privileged.rs`, `helper/src/linux.rs`, `helper/src/root.rs` | `windows/privileged.rs`, `helper/src/windows.rs` |
| Speed up | none | `windows/tools.rs` |

The rest is shared, including the cleaning engine (`cleaner.rs`) and the deletion checks (`safety.rs`). The
interface asks the backend for the platform before it draws anything (`src/lib/platform.ts`).

## Cleaning flow

1. `scan_items` measures everything and keeps the exact targets in backend memory.
2. The UI shows sizes and parts, and sends back what was ticked: item ids, each with the numbers of
   the chosen parts, or `null` for the whole item.
3. `clean_items` consumes the scan, so each scan can be used only once. `Item::narrow` reduces an item
   to its chosen parts and rejects numbers that were not in the scan.
4. User-level deletions pass `safety::check_deletable` immediately before removal.
5. Privileged actions are batched into one call, so there is one prompt.
6. The UI scans again and reports what was freed.

### Parts

An item holds one action with a list of targets, and each part points at some of them. `Item::grouped`
makes one part per `Group`, `Item::contents_of` one per folder, and `Item::delete` one per target.
Items with fewer than two parts, and commands that cannot be narrowed, are cleaned whole. Call
`.whole()` (or add the id to `WHOLE` in `devcache.rs`) when files depend on each other.

## Uninstalling an app

1. `list_apps` joins dpkg, snap and Flatpak with their menu entries, and keeps the result in the backend.
2. `plan_uninstall` simulates the removal, finds the app's files in the home folder and changes nothing.
3. `uninstall_app` consumes the plan. It refuses a running app, removes the package first, and only then
   deletes the ticked files. If the package cannot be removed, the files stay.

Files are matched by the package name, menu entry name and window class in `.config`, `.cache`,
`.local/share`, `.local/state` and dot folders. A name that two installed apps share, or that is in
`SHARED_NAMES`, never matches. Folders with other names go in `KNOWN`.

The helper repeats the simulation and refuses if APT would remove anything protected, or anything the user
was not shown. Protected packages are listed in `CORE`, `CORE_SNAPS` and `DATA_BEARING` in
`packages.rs`. Protected apps with a menu entry are shown as system apps.

## Privilege boundary

`kleansys_helper::plan` turns a `PrivAction` into fixed commands after checking it against the live
system. The helper calls `plan` itself and does not trust the app. It runs programs by absolute path
with a cleared environment, and deletes files without following symlinks.

Without the `.deb` (AppImage or development) there is no installed helper. `privileged.rs` then
plans in the app and runs each system binary through `pkexec`, which may prompt more than once.

### Windows

`privileged.rs` opens a named pipe for one run, then starts the installed program again as administrator
with `--elevated <pipe>`. That process shows no window. It reads the actions from the pipe, checks each one,
and writes its output and results back.

An action never carries a path. It names an area, such as `UpdateCache`, and the elevated process finds the
folder itself through Windows. The installer puts the program in `Program Files`, where a normal user cannot
replace it.

## Events

| Event | Payload | Used by |
| --- | --- | --- |
| `terminal` | `{ stream, line }` | terminal drawer |
| `duplicate-progress` | `{ phase, done, total }` | duplicate scan progress |

## Adding a cleaner item

- **Developer cache:** add an entry to `CACHES` in `devcache.rs`.
- **Browser:** add an entry to `BROWSERS` in `scan.rs`, including how to detect it running and
  where its profiles are. For Windows, use the list in `windows/scan.rs`.
- **Windows system folder:** add a `SystemArea` in `helper/src/windows.rs`.
- **Root item on Linux:** add a `PrivAction` variant, validate it in `plan`, and add a test that a bad
  request is refused.

List only data the tool can recreate. Anything that may hold user data must be `Risk::Danger`.
