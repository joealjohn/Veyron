<p align="center">
  <img src="assets/logo-256.png" width="96" alt="Veyron logo">
</p>

<h1 align="center">Veyron</h1>

<p align="center">
  A light, fast task manager for Windows 10 22H2 and Windows 11, written in Rust.<br>
  Processes, performance, disk health, services, start-up apps, connections and history in one native window,
  and it can take over Ctrl+Shift+Esc from Windows Task Manager (and give it back).
</p>

<p align="center">
  <img src="docs/images/tree.png" alt="Veyron's Processes page, grouped into apps and background processes">
</p>

## Why Veyron

- **Lighter than Task Manager.** About 30 MB of memory while open and 27 MB while waiting in the notification area. Idle CPU is 0.05–0.11 %. Veyron holds itself under 50 MB.
- **Fast.** A cold start takes about half a second from launch to a full process list. Page switches take under 1 ms and sorting about 0.5 ms. Kept in the notification area, Ctrl+Shift+Esc shows it instantly.
- **Responsive under load.** It runs at high priority, as Task Manager does, so you can still open it and end a runaway program when the machine is saturated.
- **Safe to replace Task Manager.** Replacing it is one button, and so is restoring it. If Veyron ever cannot start, a `.reg` file next to its settings undoes the replacement with a double-click. Windows' own Task Manager can still be opened from inside Veyron.
- **Single native window.** Built with egui and OpenGL. There is no browser engine and no .NET, just one executable of about 7 MB.

## Features

| | |
|---|---|
| **Processes** | Grouped (apps, background, Windows), tree or flat list. CPU, memory, disk, network and GPU per process, a details panel, end task / end tree, open file location. |
| **Performance** | CPU (per core), memory, each disk, network and each GPU (engines, dedicated and shared memory), with 60-second charts. Shows CPU temperature when available. |
| **Disk health** | S.M.A.R.T. / NVMe health for every drive: health verdict, temperature, life left, spare, power-on hours, unsafe shutdowns, media errors and total data read and written. NVMe needs no administrator rights. Sleeping hard drives are not woken. |
| **Services** | Start, stop and restart, change the start type, filter by state. |
| **Startup** | Every start-up entry (registry and Startup folders, per user and machine-wide) with its publisher; enable or disable it. |
| **Connections** | TCP and UDP, IPv4 and IPv6, by process; close a connection. |
| **History** | CPU, memory, GPU, disk and network recorded every 5 s, kept for 1 to 90 days, with the busiest programs for any range. |
| **Monitors** | A desktop panel and a taskbar readout. Choose which readings each shows (CPU, CPU temperature, memory, GPU, disk, network). They step aside for full-screen apps and games. |
| **Task Manager** | Replace or restore Windows Task Manager; open the original at any time. |
| **Administrator** | Optionally always run as administrator without a prompt each time (Windows asks once to set it up). |

## Screenshots

| Performance | GPU |
|---|---|
| ![CPU performance with per-core charts](docs/images/perf.png) | ![GPU performance](docs/images/gpu.png) |

| Disk health | History |
|---|---|
| ![Disk page with drive health](docs/images/disk.png) | ![History page](docs/images/history.png) |

| Services | Settings |
|---|---|
| ![Services page](docs/images/services.png) | ![Settings page](docs/images/settings.png) |

| Desktop monitor | Taskbar monitor |
|---|---|
| ![Desktop monitor panel](docs/images/desktop-monitor.png) | ![Taskbar monitor beside the notification area](docs/images/taskbar-monitor.png) |

## Install

1. From the [latest release](../../releases/latest), download either:
   - `Veyron_<version>_x64.exe`: portable. Run it directly; nothing to install.
   - `Veyron_<version>_x64.zip`: the same exe with the installer. Unzip it, then right-click `install.ps1` > **Run with PowerShell**.

   `SHA256SUMS.txt` has the checksums of both.
2. The installer:
   - installs for your account in `%LOCALAPPDATA%\Programs\Veyron` with a Start menu entry and an entry in Settings > Apps.
   - then asks Windows once so Veyron can always run as administrator without asking again. Say No, or run `install.ps1 -NoAdmin`, to keep standard rights. You can change this later in Settings > Permissions.
3. To uninstall, use Settings > Apps > Veyron > Uninstall, or run `uninstall.ps1`. This puts Windows back as it was: Task Manager restored, the start-up entry, the administrator task and its copy removed. Your settings and history stay unless you pass `-RemoveData`.

**Requirements:** Windows 10 22H2 or Windows 11, x64, and a graphics driver with OpenGL 2 or later (any PC with its GPU driver installed).

### Replace Task Manager

Veyron > Settings > Task Manager > **Replace**. Windows asks for administrator consent once, and then Ctrl+Shift+Esc, the taskbar menu and `taskmgr` open Veyron. To undo it:

- choose **Restore** on the same page, or
- double-click `%LOCALAPPDATA%\Veyron\Restore Windows Task Manager.reg`, which works even if Veyron cannot start, or
- run `uninstall.ps1`.

Veyron uses Windows' standard *Image File Execution Options* `Debugger` value for `taskmgr.exe`. It only ever removes a value that points at Veyron. If another tool has replaced Task Manager, Veyron leaves that alone.

### Open instantly

Each launch of a graphics app costs a few hundred milliseconds while the graphics driver sets up the window. For an instant Ctrl+Shift+Esc, turn on the following in Components:

- **Show Veyron in the notification area**
- **Close to the notification area**
- **Start with Windows**

Veyron then waits hidden, using about 27 MB, and Ctrl+Shift+Esc just shows it.

### CPU temperature

Windows has no supported API for CPU temperature, so Veyron reads it through [PawnIO](https://pawnio.eu). PawnIO is a free, signed driver, also used by Argus and LibreHardwareMonitor. Install PawnIO and run Veyron as administrator, and the temperature appears on the CPU page and in the monitors. It works on Intel CPUs and AMD Ryzen (families 17h–1Ah). Settings > Permissions shows whether it is reading.

### Always run as administrator

Some actions need administrator rights: controlling services, closing connections, machine-wide start-up apps, and CPU temperature. If you turn this on, Windows asks once. Veyron then copies itself to `%ProgramFiles%\Veyron`, a folder only administrators can change, and registers a scheduled task for your account only. That task starts that copy with the highest rights.

Later launches start through the task with no prompt. If that ever fails, Veyron simply opens with standard rights. After an update, Settings shows an **Update** button, because Veyron never copies a new file into Program Files by itself.

## Build from source

Requires Rust (stable, 2024 edition) and the MSVC toolchain.

```powershell
cargo build --release
```

```powershell
.\tools\package.ps1
```

`package.ps1` builds the release. It writes `dist\Veyron\` and the release assets `dist\Veyron_<version>_x64.exe`, `.zip` and `SHA256SUMS.txt`. The package contains `veyron.exe`, the install and uninstall scripts, a README and `THIRD-PARTY-NOTICES.txt`, which is generated from Cargo's metadata.

The workspace has two crates:

- `crates/veyron-core`: all Windows readings and actions (processes, PDH, GPU via D3DKMT, disks, S.M.A.R.T./NVMe, services, start-up, connections, history, Task Manager replacement, administrator start, PawnIO).
- `crates/veyron-app`: the egui window, the pages, the notification-area icon and the desktop and taskbar monitors.

```powershell
cargo test --workspace
```

## Releasing

Releases are built and published by GitHub Actions ([`.github/workflows/release.yml`](.github/workflows/release.yml)):

1. Set the new version in `Cargo.toml` (`[workspace.package] version`). The exe's version information is taken from it.
2. Add a `## [x.y.z] - YYYY-MM-DD` section at the top of [`CHANGELOG.md`](CHANGELOG.md). It becomes the release notes.
3. Commit, then tag and push:

   ```powershell
   git tag -a vx.y.z -m "Veyron x.y.z"
   ```

   ```powershell
   git push origin main vx.y.z
   ```

The workflow checks that the tag, `Cargo.toml` and `CHANGELOG.md` agree, then runs the tests and builds the package. It publishes the release with the portable exe, the zip and `SHA256SUMS.txt`.

## Acknowledgements

- [egui / eframe](https://github.com/emilk/egui): the window, widgets, tables and charts.
- [windows-rs](https://github.com/microsoft/windows-rs): Rust bindings for the Windows APIs behind every reading.
- [glow, glutin, winit](https://github.com/rust-windowing): OpenGL drawing and the native window.
- [PawnIO](https://pawnio.eu) by namazso: the driver and modules behind the CPU temperature. The two modules are embedded unmodified under the LGPL-2.1; see `crates/veyron-core/assets/pawnio`.
- [Argus](https://github.com/Ray-lea/Argus): the design reference for the pages and their layout. Veyron is an independent reimplementation, and no Argus code is included.

Licences of every bundled component are in `THIRD-PARTY-NOTICES.txt` next to `veyron.exe`.

## Licence

Veyron is released under the [MIT Licence](LICENSE). The bundled PawnIO modules keep their own licence, the LGPL-2.1 (see `crates/veyron-core/assets/pawnio`). Every other bundled component is listed with its licence in `THIRD-PARTY-NOTICES.txt`.
