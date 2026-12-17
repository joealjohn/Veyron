# Builds the release and lays out dist\Veyron, plus the release assets
# dist\Veyron_<version>_<arch>.zip, .exe and SHA256SUMS.txt. dist\Veyron holds:
# veyron.exe, LICENSE, THIRD-PARTY-NOTICES.txt, install.ps1, uninstall.ps1, README.txt.
param([string]$Target = "x86_64-pc-windows-msvc")
$ErrorActionPreference = "Stop"
$root = Resolve-Path "$PSScriptRoot\.."
Push-Location $root
# cargo reports progress on stderr, which Windows PowerShell 5.1 turns into
# errors under "Stop"; judge the build by its exit code instead.
$ErrorActionPreference = "Continue"
try { cargo build --release --target $Target 2>&1 | Out-Host } finally { Pop-Location }
if ($LASTEXITCODE) { throw "build failed" }
$ErrorActionPreference = "Stop"
# dist\Veyron may be what Windows starts for Task Manager (Settings > Replace
# Task Manager), so it is never deleted: everything is laid out in a staging
# folder first and then copied over, one file at a time.
$out = Join-Path $root "dist\Veyron"
$stage = Join-Path $root "dist\.stage"
Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage, $out | Out-Null
Copy-Item (Join-Path $root "target\$Target\release\veyron.exe") $stage
& "$PSScriptRoot\notices.ps1" -Out (Join-Path $stage "THIRD-PARTY-NOTICES.txt") -Target $Target
Copy-Item "$PSScriptRoot\install.ps1", "$PSScriptRoot\uninstall.ps1", "$PSScriptRoot\README.txt", "$root\LICENSE" $stage
# A running veyron.exe cannot be overwritten but can be renamed: it moves
# aside (deleted by the next run) and the new one takes its place, so the
# path Windows starts for Task Manager always holds a working exe.
$exe = Join-Path $out "veyron.exe"
Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue
if (Test-Path $exe) {
    try { [IO.File]::Open($exe, "Open", "ReadWrite", "None").Close() }
    catch { Rename-Item $exe "veyron.exe.old"; "veyron.exe was running: the old copy is now veyron.exe.old" }
}
Copy-Item "$stage\*" $out -Force
Remove-Item $stage -Recurse -Force
$ver = (Get-Item (Join-Path $out "veyron.exe")).VersionInfo.ProductVersion
$arch = if ($Target -like "aarch64*") { "arm64" } else { "x64" }
# Release assets, named like Veyron_0.1.0_x64.zip: the zip (with the
# installer), the portable exe on its own, and their SHA-256 sums.
$dist = Join-Path $root "dist"
$zip = Join-Path $dist "Veyron_${ver}_${arch}.zip"
$portable = Join-Path $dist "Veyron_${ver}_${arch}.exe"
Remove-Item $zip, $portable -ErrorAction SilentlyContinue
Get-ChildItem $out -Exclude *.old | Compress-Archive -DestinationPath $zip
Copy-Item (Join-Path $out "veyron.exe") $portable
$sums = foreach ($f in $portable, $zip) { "{0}  {1}" -f (Get-FileHash $f -Algorithm SHA256).Hash.ToLowerInvariant(), (Split-Path $f -Leaf) }
[IO.File]::WriteAllText((Join-Path $dist "SHA256SUMS.txt"), (($sums -join "`n") + "`n"))
"Packaged $zip, $portable and SHA256SUMS.txt"
