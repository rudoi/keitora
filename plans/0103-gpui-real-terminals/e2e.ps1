<#
.SYNOPSIS
The guarded sandbox E2E for real terminals: a scripted session run on the sandbox's own
keitora-herdr server, with the live state snapshotted before and after.

.DESCRIPTION
Runs only against a fresh sandbox and a temp data and config home. It touches nothing of the
user's: the live herdr server is only read (its markers and `status`), the live registry and task
DBs only hashed. Every artifact goes under a new folder in %TEMP%. It stops at the first failed
guard and leaves the run folder for inspection; after a clean run it deletes it.

Needs: a quiet machine (no other build linking, no keitora-gpui running), a debug `perf` build of
keitora-gpui in this worktree, and a keitora-herdr build to pin (-HerdrBin).

.EXAMPLE
pwsh -File plans/0103-gpui-real-terminals/e2e.ps1 -HerdrBin <path to keitora-herdr.exe>
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $HerdrBin,
    [string] $Exe = 'target\debug\keitora-gpui.exe',
    [switch] $Keep
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Set-Location $repo

function Stop-Run([string] $why) {
    Write-Host "STOP: $why"
    Write-Host "run folder kept: $t"
    exit 1
}

# 0. The gate: nothing building or running the app.
foreach ($name in 'cl', 'link', 'UnrealBuildTool', 'keitora-gpui') {
    if (Get-Process -Name $name -ErrorAction SilentlyContinue) {
        Write-Host "not quiet: $name is running"; exit 1
    }
}
if (-not (Test-Path $HerdrBin)) { Write-Host "no keitora-herdr at $HerdrBin"; exit 1 }
if (-not (Test-Path $Exe)) { Write-Host "no app build at $Exe (cargo build -p keitora-gpui --features perf -j 4)"; exit 1 }

# 1. The run folder and the temp homes (KEITORA_HOME is left alone: the guards read it).
$run = 'e2e-' + -join ((48..57) + (97..122) | Get-Random -Count 10 | ForEach-Object { [char]$_ })
$t = Join-Path $env:TEMP "keitora-gpui-e2e\$run"
New-Item -ItemType Directory $t | Out-Null
$env:KEITORA_CONFIG_HOME = Join-Path $t 'cfg'
$env:KEITORA_GPUI_DATA_DIR = Join-Path $t 'data'
Write-Host "run $run in $t"

# The live task DBs and registry, hashed (read only).
function Get-LiveHashes {
    $roots = @(
        (Join-Path $env:USERPROFILE '.keitora'),
        (Join-Path $env:APPDATA 'keitora')
    ) | Where-Object { Test-Path $_ }
    $roots | ForEach-Object {
        Get-ChildItem $_ -Recurse -File -Include '*.db', '*.toml' -ErrorAction SilentlyContinue
    } | ForEach-Object {
        # Shared read: the user's own Keitora keeps its DBs open.
        $fs = [IO.File]::Open($_.FullName, 'Open', 'Read', 'ReadWrite, Delete')
        try { $hash = (Get-FileHash -InputStream $fs).Hash } finally { $fs.Dispose() }
        [pscustomobject]@{ path = $_.FullName; hash = $hash; len = $_.Length }
    }
}
Get-LiveHashes | ConvertTo-Json | Set-Content (Join-Path $t 'live-before.json')

# 2. The sandbox.
& pwsh -NoProfile -File scripts\gpui-sandbox.ps1 -Dir (Join-Path $t 'sb') | Tee-Object (Join-Path $t 'sandbox.txt')
if ($LASTEXITCODE -ne 0) { Stop-Run 'the sandbox did not build' }

# 3. The live snapshot, before.
& pwsh -NoProfile -File scripts\gpui-live-snapshot.ps1 -Out (Join-Path $t 'before.json') -HerdrFolders |
    Tee-Object (Join-Path $t 'before.txt')
if ($LASTEXITCODE -ne 0) { Stop-Run 'the before snapshot failed' }

# 4. The scripted session run.
$report = Join-Path $t 'session-smoke.json'
& $Exe --backend real --sandbox (Join-Path $t 'sb') --terminals managed `
    --herdr-patched-bin $HerdrBin --session-smoke --perf-out $report
$smoke = $LASTEXITCODE

# 5. The live snapshot, after, and the compare.
& pwsh -NoProfile -File scripts\gpui-live-snapshot.ps1 -Out (Join-Path $t 'after.json') -HerdrFolders |
    Tee-Object (Join-Path $t 'after.txt')
& pwsh -NoProfile -File scripts\gpui-live-snapshot.ps1 (Join-Path $t 'before.json') (Join-Path $t 'after.json') |
    Tee-Object (Join-Path $t 'compare.txt')
$compare = $LASTEXITCODE
Get-LiveHashes | ConvertTo-Json | Set-Content (Join-Path $t 'live-after.json')
$changed = Compare-Object (Get-Content (Join-Path $t 'live-before.json') | ConvertFrom-Json) `
    (Get-Content (Join-Path $t 'live-after.json') | ConvertFrom-Json) -Property path, hash
$changed | Format-Table | Out-String | Set-Content (Join-Path $t 'live-diff.txt')

Write-Host "session-smoke exit $smoke; compare exit $compare; live file changes: $(@($changed).Count)"
if (Test-Path $report) { Get-Content $report | Write-Host }
if ($smoke -ne 0) { Stop-Run 'the session run failed' }
if ($compare -ne 0) { Stop-Run 'the live snapshot changed' }
if (@($changed).Count -ne 0) { Stop-Run 'a live task DB or registry changed (check it was not the user''s own Keitora)' }

Remove-Item Env:\KEITORA_CONFIG_HOME, Env:\KEITORA_GPUI_DATA_DIR
if (-not $Keep) {
    Copy-Item $report (Join-Path $env:TEMP "keitora-gpui-e2e\$run.json")
    Remove-Item -Recurse -Force $t
    Write-Host "clean; report kept at $env:TEMP\keitora-gpui-e2e\$run.json"
}
