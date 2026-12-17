Veyron - a light, fast task manager for Windows 10 22H2 and Windows 11.

Run it:      double-click veyron.exe (nothing to install).
Install:     right-click install.ps1 > Run with PowerShell. Installs for your
             account only, in %LOCALAPPDATA%\Programs\Veyron, with a Start
             menu entry. Windows then asks once for administrator consent so
             Veyron always runs as administrator without asking again; say
             No (or run install.ps1 -NoAdmin) to keep standard rights.
             Change it later: Settings > Permissions > Always run as
             administrator.
Uninstall:   Settings > Apps > Veyron > Uninstall, or run uninstall.ps1.
             This also restores Windows Task Manager if Veyron replaced it.

Replace Task Manager: Veyron > Settings > Task Manager > Replace. Windows
asks for administrator consent. Ctrl+Shift+Esc then opens Veyron. To undo,
choose Restore there, or double-click
%LOCALAPPDATA%\Veyron\Restore Windows Task Manager.reg.

CPU temperature: install PawnIO (https://pawnio.eu), the signed driver
Argus and LibreHardwareMonitor use; Veyron reads it when running as
administrator.
Monitors: Settings > Monitors adds a desktop panel and a taskbar readout,
and picks which readings each shows.

Settings and history: %LOCALAPPDATA%\Veyron.
Needs: a graphics driver with OpenGL 2 or later (any PC with its GPU driver
installed; on a virtual machine, install its display driver or the
"OpenCL and OpenGL Compatibility Pack" from the Microsoft Store).
