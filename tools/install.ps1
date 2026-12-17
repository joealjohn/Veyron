# Installs Veyron for the current user.
# Copies veyron.exe to %LOCALAPPDATA%\Programs\Veyron, adds a Start menu
# shortcut and an entry in Settings > Apps so it can be uninstalled there.
# Then Windows asks once for administrator consent so Veyron always runs as
# administrator without asking again (Settings > Always run as
# administrator). -NoAdmin skips that; Veyron then runs with standard rights.
param([switch]$NoAdmin)
$ErrorActionPreference = "Stop"
$src = $PSScriptRoot
$dest = Join-Path $env:LOCALAPPDATA "Programs\Veyron"
if (-not (Test-Path "$src\veyron.exe")) { throw "veyron.exe is not next to this script" }
# A running copy from the install folder would lock the file.
Get-Process veyron -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($dest, "OrdinalIgnoreCase") } | Stop-Process -Force
New-Item -ItemType Directory -Force $dest | Out-Null
foreach ($f in "veyron.exe", "LICENSE", "THIRD-PARTY-NOTICES.txt", "uninstall.ps1", "README.txt") {
    if (Test-Path "$src\$f") { Copy-Item "$src\$f" $dest -Force }
}
$exe = Join-Path $dest "veyron.exe"
$lnk = Join-Path ([Environment]::GetFolderPath("Programs")) "Veyron.lnk"
$sh = New-Object -ComObject WScript.Shell
$s = $sh.CreateShortcut($lnk); $s.TargetPath = $exe; $s.WorkingDirectory = $dest; $s.Description = "Veyron task manager"; $s.Save()
$key = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Veyron"
New-Item -Force $key | Out-Null
$ver = (Get-Item $exe).VersionInfo.ProductVersion
$size = [int]((Get-ChildItem $dest -File | Measure-Object Length -Sum).Sum / 1KB)
Set-ItemProperty $key -Name DisplayName -Value "Veyron"
Set-ItemProperty $key -Name DisplayVersion -Value $ver
Set-ItemProperty $key -Name DisplayIcon -Value $exe
Set-ItemProperty $key -Name InstallLocation -Value $dest
Set-ItemProperty $key -Name UninstallString -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$dest\uninstall.ps1`""
Set-ItemProperty $key -Name NoModify -Value 1 -Type DWord
Set-ItemProperty $key -Name NoRepair -Value 1 -Type DWord
Set-ItemProperty $key -Name EstimatedSize -Value $size -Type DWord
if (-not $NoAdmin) {
    $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    try {
        $p = Start-Process $exe -ArgumentList "--admin-start-on", $sid -Verb RunAs -Wait -PassThru -WindowStyle Hidden
        if ($p.ExitCode -eq 0) { "Veyron will run as administrator without asking" }
        elseif ($p.ExitCode -eq 3) { Write-Warning "Administrator start was set up for a different account; turn it on in Veyron's Settings instead" }
        else { Write-Warning "Administrator start could not be set up (code $($p.ExitCode)); Veyron runs with standard rights" }
    } catch { "Administrator permission was not given; Veyron runs with standard rights (turn it on later in Settings)" }
}
"Veyron $ver installed to $dest"
