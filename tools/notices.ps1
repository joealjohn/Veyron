# Writes THIRD-PARTY-NOTICES.txt: every crate linked into veyron.exe with its
# licence and the licence files it ships. Offline; reads Cargo's metadata.
param([string]$Out = "$PSScriptRoot\..\dist\THIRD-PARTY-NOTICES.txt", [string]$Target = "x86_64-pc-windows-msvc")
$ErrorActionPreference = "Stop"
Push-Location "$PSScriptRoot\.."
try {
    $m = cargo metadata --format-version 1 --offline --filter-platform $Target | ConvertFrom-Json
} finally { Pop-Location }
$nodes = @{}; foreach ($n in $m.resolve.nodes) { $nodes[$n.id] = $n }
$seen = @{}; $stack = New-Object System.Collections.Stack
$stack.Push(($m.packages | Where-Object name -eq "veyron").id)
while ($stack.Count) {
    $id = $stack.Pop(); if ($seen[$id]) { continue }; $seen[$id] = 1
    # Normal dependencies only: build tools and dev dependencies are not shipped.
    foreach ($d in $nodes[$id].deps) { if ($d.dep_kinds | Where-Object { $null -eq $_.kind }) { $stack.Push($d.pkg) } }
}
$pkgs = $m.packages | Where-Object { $seen[$_.id] -and $_.name -notin "veyron", "veyron-core" } | Sort-Object name, version
$sb = New-Object Text.StringBuilder
[void]$sb.AppendLine("Veyron includes the following third-party components.")
[void]$sb.AppendLine("Where a component offers a choice of licences, Veyron uses it under the first permissive one listed.")
[void]$sb.AppendLine("")
foreach ($p in $pkgs) { [void]$sb.AppendLine(("{0} {1}  -  {2}  {3}" -f $p.name, $p.version, $p.license, $p.repository)) }
foreach ($p in $pkgs) {
    $dir = Split-Path $p.manifest_path
    $files = Get-ChildItem $dir -File | Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)' }
    if (-not $files) { continue }
    [void]$sb.AppendLine(""); [void]$sb.AppendLine(("=" * 78))
    [void]$sb.AppendLine("$($p.name) $($p.version)")
    foreach ($f in $files) { [void]$sb.AppendLine("--- $($f.Name)"); [void]$sb.AppendLine((Get-Content $f.FullName -Raw)) }
}
# Embedded data that is not a crate: the PawnIO driver modules (LGPL-2.1).
$pawn = Join-Path $PSScriptRoot "..\crates\veyron-core\assets\pawnio"
if (Test-Path "$pawn\README.txt") {
    [void]$sb.AppendLine(""); [void]$sb.AppendLine(("=" * 78))
    [void]$sb.AppendLine("PawnIO modules (IntelMSR.bin, AMDFamily17.bin)")
    [void]$sb.AppendLine((Get-Content "$pawn\README.txt" -Raw))
    [void]$sb.AppendLine("--- COPYING.LGPL-2.1"); [void]$sb.AppendLine((Get-Content "$pawn\COPYING.LGPL-2.1" -Raw))
}
New-Item -ItemType Directory -Force (Split-Path $Out) | Out-Null
[IO.File]::WriteAllText($Out, $sb.ToString())
"$($pkgs.Count) components written to $Out"
