# Task Manager+

A fast, informative task manager for Windows, written in Rust (egui + sysinfo + Win32).

## Features

| Tab | What it does |
| --- | --- |
| **Processes** | Grouped into *Apps*, *Background* and *Windows* processes, or as a parent/child **tree**. Real icons and friendly names; CPU, memory, disk read/write and GPU per process, heat-mapped. Sort by any column, search by name / PID / path / command line. End task or process tree, **suspend / resume**, **efficiency mode**, set priority, **create a full memory dump**, open file location, jump to network connections. Badges flag suspended, efficiency-mode and **unsigned** executables. |
| **Process details** | Double-click a process: path, command line, working directory, user, parent, priority, **Authenticode signature** (embedded or catalog) and **SHA-256** with a VirusTotal lookup; plus **Modules** (DLLs with versions), **Threads** (with names and CPU time), **Handles** (files, registry keys, mutexes… with names) and **Environment**. |
| **Performance** | Live charts for CPU (plus every logical core), memory, each disk, each network adapter and each GPU, with detail stats and top consumers. |
| **Services** | All Win32 services: status, startup type, PID, account and description. Start / stop / restart and change startup type (Automatic, delayed, Manual, Disabled). |
| **Startup** | Run-key and Startup-folder entries with publisher and icon. Enable/disable uses the same `StartupApproved` switch as Windows Settings, so it is fully reversible. |
| **Network** | Every TCP/UDP (v4/v6) endpoint with its owning process: filter by established / listening, hide loopback, search by address or port, end the owning process. |
| **Storage** | Scan a drive or folder to see what fills it: **browse** folders largest first, or list the **largest folders** and **largest files** from anywhere in the scan. Filter by name, open in File Explorer, or check what is using an item. About 10 seconds for a million files on an SSD. |
| **File locks** | Drop a file or folder (or paste a path) to see which processes hold it open, via the Restart Manager API. |
| **History** | Up to 7 days of CPU, memory, disk, network and GPU history. Hover any moment to see **which processes were responsible**, and a table lists the heaviest processes over the range. |
| **Alerts** | Rules for a process hogging the CPU (sustained), a process using too much memory, a **possible memory leak** (steady growth over a window), system memory nearly full, and low disk space. Windows notifications, an alert log, exclusions, and optional automatic actions (lower priority / efficiency mode). |

**Liquid glass look.** On Windows 11 the window uses the system Acrylic backdrop (a live blur of whatever is behind it), with translucent panes, specular rim highlights and soft colour glows. *Settings › Appearance* switches between Liquid glass, Mica (tinted by your wallpaper, stays on when the window is inactive) and Solid. Older Windows versions fall back to Solid automatically.

**Desktop gadgets.** Small glass widgets for the desktop: an Overview (CPU, memory, GPU, disk and network bars), ring gauges for CPU, memory and GPU, and network/disk speeds with sparklines. Turn them on from *Settings › Desktop gadgets* or the tray menu; drag to move (positions are remembered), right-click for *Stay on top*, close, or open Task Manager+. They keep updating while the main window is in the tray.

**Runs in the background.** Closing the window keeps Task Manager+ in the notification area, so history and alerts keep working; exit from the tray icon's menu. *Settings › Start with Windows* launches it hidden at sign-in, and after an update the new version takes that over the first time you run it. Only one instance runs at a time: launching it again brings the existing window back.

The header cards (CPU, Memory, Disk, Network, GPU) are always visible; click one to open it in Performance. The *System info* panel lists the machine's CPU, memory, GPU, disks, network adapters and board.

Keyboard: `Ctrl+F` search, `Esc` clear search, `Del` end the selected task.

## Build

Requires a Rust toolchain (stable, MSVC or GNU target).

```powershell
cargo run --release
```

The optimised binary is `target\release\task-manager-plus.exe`; it is self-contained and can be copied anywhere.

The icon and version info are embedded at build time, which needs a resource compiler: `rc.exe` from the Windows SDK on the MSVC toolchain, or `windres` (part of MinGW/binutils) on the GNU toolchain.

## Notes

- **Every process is measured, without admin rights**: CPU, memory and I/O come from one system-wide query, so protected processes such as WSL's virtual machine (`vmmemWSL`), Memory Compression and Defender are included. WSL's disk use can't be attributed to it; Windows itself reports none.
- **Sorting.** By name, processes are grouped into Apps / Background / Windows. By any other column they form one list, re-ranked every 3 seconds from average usage so rows don't jump around; the numbers themselves stay live.
- **Storage sizes are size on disk**, not file length, so sparse disk images, compressed files and cloud-only files count for what they really occupy. Files with several names (hard links) are counted once, and junctions and symbolic links are not followed. Items under 1 MB are summed up rather than listed. Folders Windows won't let you read are reported; running as administrator reads most of them.
- **Administrator rights.** Without elevation you can see everything but cannot control services, other users' or system processes, or machine-wide (HKLM) startup entries. Use *Run as administrator* in the header.
- **Data** lives in `%LOCALAPPDATA%\TaskManagerPlus`: `history.bin` (system metrics every 10 s, ~2.5 MB/week), `processes.bin` (top processes per record), `alerts.log`, `settings.ini`, and `Dumps\`. History older than 7 days is pruned on start.
- **Command line:** `--minimized` starts hidden in the tray (used by *Start with Windows*).
- **While hidden** in the tray it samples every 2 s or more, skips work only the window needs, and hands its resident memory back to Windows: about 0.2% CPU and a ~10 MB working set (re-trimmed every minute).
- **Signature checks** run lazily, for executables outside the Windows folder that are on screen, on a background-priority thread, with revocation checks disabled so nothing goes to the network.
- **Footprint.** About 100 MB with the window open (more when maximised: the GPU driver sizes its buffers to the window) and well under 1% CPU at a 1 s update rate. Most of that is the graphics driver loaded to draw the window. It renders with OpenGL rather than wgpu (wgpu used ~4× the memory, and its software-rendering path even more), fonts for CJK and other scripts are loaded on first use, and tabs drop their cached data when you leave them.
- **GPU** figures come from the Windows `GPU Engine` performance counters (the busiest engine, like Task Manager).
- **Per-process network throughput** is not shown: Windows only exposes it through ETW tracing. The Network tab shows each process's connections instead.

## Development

```powershell
cargo test
```

`TMPLUS_DATA_DIR` points the app at a different data folder, so tests never touch your real history or settings.

Debug builds have a visual self-test: it opens every tab, saves a screenshot of each as BMP into the given folder and exits. The Storage steps scan the folder in `TMPLUS_SCAN`, or the current one.

```powershell
$env:TMPLUS_SELFTEST = "$env:TEMP\tmplus-shots"; cargo run
```

## Layout

```
build.rs         renders the icon to a multi-size .ico and embeds it with version info
src/
  main.rs        window setup
  icon.rs        the app icon, drawn in code (shared by the window and the .exe)
  app.rs         shell: header, metric cards, tabs, status bar, navigation
  sampler.rs     background thread that owns sysinfo and publishes snapshots
  history.rs     7-day binary history store (system metrics + top processes)
  alerts.rs      alert rules engine and alert log
  settings.rs    settings.ini load/save
  theme.rs       colours, fonts, formatting
  selftest.rs    debug-only screenshot walkthrough
  ui/            one module per tab, plus charts and widgets
  win/           Win32 wrappers: processes (suspend, efficiency, dumps), services, startup,
                 connections, file locks, storage scan, exe metadata, tray + single instance, signatures,
                 and process inspection (modules, threads, handles)
```

## License

[MIT](LICENSE)
