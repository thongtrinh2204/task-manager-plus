# Task Manager+

A fast, informative task manager for Windows, written in Rust (egui + sysinfo + Win32).

## Features

| Tab | What it does |
| --- | --- |
| **Processes** | Grouped into *Apps*, *Background* and *Windows* processes, with real icons and friendly names. CPU, memory, disk read/write and GPU per process, heat-mapped. Sort by any column, search by name / PID / path / command line. End task, end process tree (with confirmation for critical system processes), set priority, open file location, jump to the process's network connections. |
| **Performance** | Live charts for CPU (plus every logical core), memory, each disk, each network adapter and each GPU, with detail stats and top consumers. |
| **Services** | All Win32 services: status, startup type, PID, account and description. Start / stop / restart and change startup type (Automatic, delayed, Manual, Disabled). |
| **Startup** | Run-key and Startup-folder entries with publisher and icon. Enable/disable uses the same `StartupApproved` switch as Windows Settings, so it is fully reversible. |
| **Network** | Every TCP/UDP (v4/v6) endpoint with its owning process: filter by established / listening, hide loopback, search by address or port, end the owning process. |
| **File locks** | Drop a file or folder (or paste a path) to see which processes hold it open, via the Restart Manager API. |
| **History** | Up to 7 days of CPU, memory, disk, network and GPU history with range picker and a synced hover crosshair. |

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

- **Administrator rights.** Without elevation you can see everything but cannot control services, other users' or system processes, or machine-wide (HKLM) startup entries. Use *Run as administrator* in the header.
- **History** is recorded every 10 s while the app is running, to `%LOCALAPPDATA%\TaskManagerPlus\history.bin` (about 2.5 MB per week). Records older than 7 days are pruned on start.
- **Footprint.** About 100 MB of memory and well under 1% CPU at a 1 s update rate. It renders with OpenGL rather than wgpu (roughly half the memory), and fonts for CJK and other scripts are pulled from Windows on first use instead of being preloaded.
- **GPU** figures come from the Windows `GPU Engine` performance counters (the busiest engine, like Task Manager).
- **Per-process network throughput** is not shown: Windows only exposes it through ETW tracing. The Network tab shows each process's connections instead.

## Development

Debug builds have a visual self-test: it opens every tab, saves a screenshot of each as BMP into the given folder and exits.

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
  history.rs     7-day binary history store
  theme.rs       colours, fonts, formatting
  selftest.rs    debug-only screenshot walkthrough
  ui/            one module per tab, plus charts and widgets
  win/           Win32 wrappers: processes, services, startup, connections, file locks, exe metadata
```

## License

[MIT](LICENSE)
