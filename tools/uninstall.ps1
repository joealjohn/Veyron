# Removes Veyron and puts Windows back as it was: Task Manager restored (if
# Veyron replaced it; Windows asks for administrator consent), the sign-in
# start entry, the Start menu shortcut, the Apps entry and the program
# folder removed. Settings and history in %LOCALAPPDATA%\Veyron are kept
# unless -RemoveData is given.
param([switch]$RemoveData)
$ErrorActionPreference = "Continue"
$dest = Join-Path $env:LOCALAPPDATA "Programs\Veyron"
Get-Process veyron -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($dest, "OrdinalIgnoreCase") } | Stop-Process -Force

# Task Manager: remove only the Debugger value, and only if it names Veyron.
# "Always run as administrator": its task and the copy in Program Files.
$ifeo = "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe"
$dbg = (Get-ItemProperty $ifeo -Name Debugger -ErrorAction SilentlyContinue).Debugger
$task = "\Veyron\Run as administrator"
$adminCopy = Join-Path $env:ProgramFiles "Veyron"
$hasTask = $null -ne (Get-ScheduledTask -TaskPath "\Veyron\" -TaskName "Run as administrator" -ErrorAction SilentlyContinue)
if (($dbg -and $dbg -match 'veyron\.exe') -or $hasTask -or (Test-Path $adminCopy)) {
    # Elevated: remove the value, then the key if Veyron left it empty
    # (Windows has no taskmgr.exe key until something adds one); remove the
    # task, stop the administrator copy and delete its folder.
    $cmd = "`$k = '$ifeo'; Remove-ItemProperty `$k -Name Debugger -ErrorAction SilentlyContinue; `$i = Get-Item `$k -ErrorAction SilentlyContinue; if (`$i -and `$i.ValueCount -eq 0 -and `$i.SubKeyCount -eq 0) { Remove-Item `$k }; schtasks.exe /Delete /TN '$task' /F 2>&1 | Out-Null; Get-Process veyron -ErrorAction SilentlyContinue | Where-Object { `$_.Path -and `$_.Path.StartsWith('$adminCopy', 'OrdinalIgnoreCase') } | Stop-Process -Force; Start-Sleep -Milliseconds 300; Remove-Item '$adminCopy' -Recurse -Force -ErrorAction SilentlyContinue"
    try { Start-Process powershell.exe -ArgumentList "-NoProfile", "-Command", $cmd -Verb RunAs -Wait -WindowStyle Hidden } catch { Write-Warning "Task Manager was not restored: administrator permission was not given" }
}

$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$cmd = (Get-ItemProperty $run -Name Veyron -ErrorAction SilentlyContinue).Veyron
if ($cmd -and $cmd -match 'veyron\.exe') { Remove-ItemProperty $run -Name Veyron }
# StartupApproved keeps a disabled flag per entry; remove ours too.
Remove-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" -Name Veyron -ErrorAction SilentlyContinue

Remove-Item (Join-Path ([Environment]::GetFolderPath("Programs")) "Veyron.lnk") -ErrorAction SilentlyContinue
Remove-Item "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Veyron" -Recurse -ErrorAction SilentlyContinue
Remove-Item $dest -Recurse -Force -ErrorAction SilentlyContinue
if ($RemoveData) { Remove-Item (Join-Path $env:LOCALAPPDATA "Veyron") -Recurse -Force -ErrorAction SilentlyContinue }
"Veyron removed" + ($(if ($RemoveData) { " with its settings and history" } else { "; settings and history kept in $env:LOCALAPPDATA\Veyron" }))
