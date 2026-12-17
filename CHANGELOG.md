# Changelog

Each version's section becomes its GitHub release notes. When releasing, add a
section headed `## [x.y.z] - YYYY-MM-DD` at the top, set the same version in
`Cargo.toml`, then push the tag `vx.y.z` (see "Releasing" in the README).

## [0.1.0] - 2026-12-17

The first release of Veyron, a light, fast task manager for Windows 10 22H2 and Windows 11.

### Highlights

- **Lighter than Task Manager:** about 30 MB open, 27 MB waiting in the notification area, and 0.05–0.11 % CPU at idle.
- **Opens instantly** from the notification area. A cold start takes about half a second.
- **Replaces Windows Task Manager** (Ctrl+Shift+Esc) with one button, and restores it with one button. There is also a `.reg` undo file that works even if Veyron cannot start.

### Features

- **Processes:** grouped into apps, background and Windows processes, as a tree or a flat list. Columns for CPU, memory, disk, network and GPU. A details panel; end task or end the whole tree; open file location.
- **Performance:** CPU (per core), memory, every disk, network and every GPU (engines, dedicated and shared memory), with 60-second charts.
- **Disk health:** S.M.A.R.T. and NVMe health for every drive, with temperature, life left, spare, power-on hours, unsafe shutdowns, media errors and lifetime reads and writes. NVMe needs no administrator rights.
- **CPU temperature** through the signed [PawnIO](https://pawnio.eu) driver, for Intel and AMD Ryzen.
- **Services:** start, stop, restart and change the start type.
- **Startup:** every start-up entry with its publisher; enable or disable it.
- **Connections:** TCP and UDP over IPv4 and IPv6, by process; close a connection.
- **History:** readings recorded every 5 s and kept for 1 to 90 days, with the busiest programs for any range.
- **Desktop and taskbar monitors.** Choose which readings each shows. They step aside for full-screen apps and games.
- **Always run as administrator, without a prompt each time.** Windows asks once; the installer offers it.

### Downloads

- `Veyron_0.1.0_x64.exe`: portable. Run it directly; nothing to install.
- `Veyron_0.1.0_x64.zip`: the exe plus `install.ps1` (Start menu entry, Settings > Apps entry, optional administrator start), `uninstall.ps1`, `LICENSE` and `THIRD-PARTY-NOTICES.txt`.
- `SHA256SUMS.txt`: SHA-256 checksums of both.

Windows SmartScreen may warn that the exe is from an unknown publisher, because it is not code-signed yet. Choose **More info > Run anyway**, or check the file against `SHA256SUMS.txt` first.
