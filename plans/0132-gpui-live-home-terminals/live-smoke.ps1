<#
.SYNOPSIS
The guarded live smoke: one plain shell lane on the user's live home, run by the GPUI preview
on its own keitora-herdr server, with the live state checked just before and just after.

.DESCRIPTION
Runs `keitora-gpui --backend real --live-home --terminals managed --session-smoke --smoke-lane
<Project>/<Worktree>`. The app launches one cmd in that worktree, echoes, terminates and
stops everything. It runs no agent, writes no hook row, opens no task DB, and calls the live
herdr only for `status` and `pane list`.

This script never runs herdr, never writes a live file, and selects or stops only the one
app process it starts (whose Job ends its server). Everything it writes goes under a new
folder in %TEMP%. Before the run:
- the gate: a quiet machine, cmd's AutoRun unset, the lane's worktree there;
- backups of the registry and every task DB (with -wal/-shm), by plain shared reads;
- the lane's worktree_sessions rows, read from copies.

Just before and just after the app, it takes:
- gpui-live-snapshot;
- hashes of the registry and every task DB;
- the lane worktree's git state;
- the AutoRun and AUMID registry values;
- the Tauri log's length.

After the run it checks:
- no keitora-herdr runs from -HerdrBin;
- the live herdr server is the same one;
- the Tauri Keitora still runs with no new ERROR lines;
- nothing the preview could have written changed.

It stops at the first failed check, keeps the run folder, and never retries. A clean run
deletes the folder, keeping the app's (scrubbed) report.

Expected noise: herdr's resume.db and its WAL, Keitora's logs, and every task DB's -wal and
-shm are the live apps' own writes. They are listed, not failed. A changed task DB main file,
registry, git state or registry value is a failure.

-DryRunSandbox <dir> runs the same flow with the app's registry pointed at a sandbox (its
KEITORA_CONFIG_HOME) and the lane in one of the sandbox's worktrees. The live herdr is still
the real one, so the gate reads it, and every live check still runs. Use it before the real
run.

.EXAMPLE
pwsh -File plans/0132-gpui-live-home-terminals/live-smoke.ps1 -Project proj -Worktree main `
    -WorktreeDir D:\repos\proj -HerdrBin <keitora-herdr.exe>
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Project,
    [Parameter(Mandatory)] [string] $Worktree,
    [Parameter(Mandatory)] [string] $WorktreeDir,
    [Parameter(Mandatory)] [string] $HerdrBin,
    [string] $Exe = 'target\debug\keitora-gpui.exe',
    [int] $TimeoutSec = 180,
    [string] $DryRunSandbox,
    [switch] $Keep
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Set-Location $repo

$run = 'live-' + -join ((48..57) + (97..122) | Get-Random -Count 10 | ForEach-Object { [char]$_ })
$t = Join-Path $env:TEMP "keitora-gpui-live\$run"
$findings = [System.Collections.Generic.List[string]]::new()

function Stop-Run([string] $why) {
    Write-Host "STOP: $why"
    if (Test-Path $t) {
        $findings | Set-Content (Join-Path $t 'findings.txt')
        Write-Host "run folder kept: $t"
    }
    exit 1
}

# ---- 0. The gate -----------------------------------------------------------------------------
foreach ($name in 'cl', 'link', 'UnrealBuildTool', 'keitora-gpui') {
    if (Get-Process -Name $name -ErrorAction SilentlyContinue) { Write-Host "not quiet: $name is running"; exit 1 }
}
foreach ($k in 'HKCU:\Software\Microsoft\Command Processor', 'HKLM:\Software\Microsoft\Command Processor') {
    $item = Get-ItemProperty -Path $k -ErrorAction SilentlyContinue
    if ($item -and $item.PSObject.Properties['AutoRun'] -and $item.AutoRun) {
        Write-Host "cmd's AutoRun is set under ${k}: every new cmd would run it in the worktree"; exit 1
    }
}
foreach ($p in $HerdrBin, $Exe) { if (-not (Test-Path $p)) { Write-Host "missing: $p"; exit 1 } }
if (-not (Test-Path (Join-Path $WorktreeDir '.git'))) { Write-Host "$WorktreeDir is not a git worktree"; exit 1 }
$tauri = @(Get-Process -Name 'keitora-app' -ErrorAction SilentlyContinue)
if (-not $DryRunSandbox -and $tauri.Count -eq 0) { Write-Host "the user's Keitora isn't running (nothing to compare against)"; exit 1 }

New-Item -ItemType Directory -Force $t | Out-Null
$data = Join-Path $t 'data'
New-Item -ItemType Directory $data | Out-Null
Write-Host "run $run in $t (data folder $data)"

$keitoraHome = Join-Path $env:USERPROFILE '.keitora'
$liveRegistry = Join-Path $env:APPDATA 'keitora\keitora.toml'
$appRegistry = if ($DryRunSandbox) { Join-Path $DryRunSandbox 'config\keitora\keitora.toml' } else { $liveRegistry }
$laneDbRoot = if ($DryRunSandbox) { Join-Path $DryRunSandbox 'home' } else { $keitoraHome }

# ---- Reads (shared, read only) ----------------------------------------------------------------
function Open-Shared([string] $path) { [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite, Delete') }

function Get-Hash([string] $path) {
    if (-not (Test-Path -LiteralPath $path)) { return $null }
    $fs = Open-Shared $path
    try { (Get-FileHash -InputStream $fs).Hash } finally { $fs.Dispose() }
}

function Copy-Shared([string] $from, [string] $to) {
    $src = Open-Shared $from
    try {
        $dst = [IO.File]::Create($to)
        try { $src.CopyTo($dst) } finally { $dst.Dispose() }
    } finally { $src.Dispose() }
}

function Get-TaskDbs([string] $root) {
    Get-ChildItem $root -Recurse -Depth 3 -File -Filter 'tasks.db' -ErrorAction SilentlyContinue |
        ForEach-Object { $_.FullName }
}

# Every file the preview could write that must not change: the registries and every task DB's
# main file (their -wal/-shm are the live apps' own, listed only).
function Get-Watched {
    $files = @($liveRegistry, $appRegistry) + @(Get-TaskDbs $keitoraHome) + @(Get-TaskDbs $laneDbRoot)
    $files | Sort-Object -Unique | ForEach-Object {
        [pscustomobject]@{ path = $_; hash = (Get-Hash $_); wal = (Get-Hash "$_-wal"); shm = (Get-Hash "$_-shm") }
    }
}

# The lane's rows (by worktree name) from copies of each candidate DB, never the live file.
function Get-LaneRows([string] $tag) {
    $dir = Join-Path $t "copies-$tag"
    New-Item -ItemType Directory -Force $dir | Out-Null
    $rows = @()
    $i = 0
    foreach ($db in Get-TaskDbs $laneDbRoot) {
        $i++
        $copy = Join-Path $dir "$i.db"
        Copy-Shared $db $copy
        foreach ($ext in '-wal', '-shm') { if (Test-Path "$db$ext") { Copy-Shared "$db$ext" "$copy$ext" } }
        $py = "import sqlite3,sys,json`ncon=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)`ntry:`n  r=con.execute('SELECT worktree,state,current_task_id,pid,last_heartbeat,session_id FROM worktree_sessions WHERE worktree=?',(sys.argv[2],)).fetchall()`nexcept Exception as e:`n  r=[['error',str(e)]]`nprint(json.dumps(r))"
        $out = & py -I -c $py $copy $Worktree
        $rows += [pscustomobject]@{ db = $db; rows = ($out -join '') }
    }
    $rows
}

function Get-GitState {
    $g = @('-C', $WorktreeDir, '--no-optional-locks', '-c', 'core.fsmonitor=false')
    $gitDir = (& git @g rev-parse --absolute-git-dir).Trim()
    [pscustomobject]@{
        status   = ((& git @g status --porcelain=v2 -z --untracked-files=all --ignored) -join '|')
        head     = (& git @g rev-parse HEAD).Trim()
        index    = Get-Hash (Join-Path $gitDir 'index')
        headFile = Get-Hash (Join-Path $gitDir 'HEAD')
        log      = Get-Hash (Join-Path $gitDir 'logs\HEAD')
        agentDirs = (@('.claude', '.codex') | ForEach-Object {
                $d = Join-Path $WorktreeDir $_
                if (Test-Path $d) { Get-ChildItem $d -Recurse -File | ForEach-Object { "$($_.FullName)|$($_.Length)|$($_.LastWriteTimeUtc.Ticks)" } }
            }) -join ';'
    }
}

function Get-RegValues {
    $vals = foreach ($k in 'HKCU:\Software\Microsoft\Command Processor', 'HKLM:\Software\Microsoft\Command Processor', 'HKCU:\Software\Classes\AppUserModelId\com.keitora.gpui-preview') {
        $p = Get-ItemProperty -Path $k -ErrorAction SilentlyContinue
        "$k=" + $(if ($p) { ($p.PSObject.Properties | Where-Object { $_.Name -notlike 'PS*' } | ForEach-Object { "$($_.Name):$($_.Value)" }) -join ',' } else { '<none>' })
    }
    $vals -join "`n"
}

function Get-TauriLog {
    $log = Join-Path $keitoraHome 'logs\keitora.log'
    if (Test-Path $log) { (Get-Item $log).Length } else { 0 }
}

function Save([string] $name, $value) { $value | ConvertTo-Json -Depth 5 | Set-Content (Join-Path $t $name) }

# ---- 1. Backups, then the before state ---------------------------------------------------------
$backup = Join-Path $t ("backup-" + (Get-Date -Format 'yyyyMMdd-HHmmss'))
New-Item -ItemType Directory $backup | Out-Null
$n = 0
foreach ($f in @($liveRegistry, $appRegistry) + @(Get-TaskDbs $keitoraHome) + @(Get-TaskDbs $laneDbRoot) | Sort-Object -Unique) {
    foreach ($ext in '', '-wal', '-shm') {
        if (Test-Path "$f$ext") { $n++; Copy-Shared "$f$ext" (Join-Path $backup ("$n-" + (Split-Path "$f$ext" -Leaf))) }
    }
}
"$n files backed up" | Write-Host
$rowsBefore = Get-LaneRows 'before'
Save 'lane-rows-before.json' $rowsBefore

& pwsh -NoProfile -File scripts\gpui-live-snapshot.ps1 -Out (Join-Path $t 'before.json') -HerdrFolders | Tee-Object (Join-Path $t 'before.txt')
if ($LASTEXITCODE -ne 0) { Stop-Run 'the before snapshot failed' }
$watchedBefore = Get-Watched
$gitBefore = Get-GitState
$regBefore = Get-RegValues
$logBefore = Get-TauriLog
Save 'watched-before.json' $watchedBefore
Save 'git-before.json' $gitBefore

# ---- 2. The run (the only process this script starts) ----------------------------------------
foreach ($v in Get-ChildItem Env: | Where-Object { $_.Name -like 'HERDR_*' -or $_.Name -like 'KEITORA_*' -or $_.Name -like 'GIT_*' }) {
    Remove-Item "Env:\$($v.Name)"
}
$env:KEITORA_GPUI_DATA_DIR = $data
$env:KEITORA_GPUI_LIVE_HOME = 'signed-off'
if ($DryRunSandbox) { $env:KEITORA_CONFIG_HOME = Join-Path $DryRunSandbox 'config' }
$left = @(Get-ChildItem Env: | Where-Object { $_.Name -like 'HERDR_*' -or $_.Name -like 'GIT_*' })
if ($left.Count) { Stop-Run "inherited variables remain: $($left.Name -join ', ')" }

$report = Join-Path $t 'session-smoke.json'
$started = Get-Date
$app = Start-Process -FilePath (Resolve-Path $Exe) -PassThru -NoNewWindow -ArgumentList @(
    '--backend', 'real', '--live-home', '--terminals', 'managed', '--session-smoke',
    '--smoke-lane', "$Project/$Worktree", '--herdr-patched-bin', $HerdrBin, '--perf-out', $report)
if (-not $app.WaitForExit($TimeoutSec * 1000)) {
    $findings.Add("the app ran past ${TimeoutSec}s and was stopped")
    Stop-Process -Id $app.Id -Force
    $app.WaitForExit(10000) | Out-Null
}
$smoke = $app.ExitCode
Remove-Item Env:\KEITORA_GPUI_LIVE_HOME, Env:\KEITORA_GPUI_DATA_DIR
if ($DryRunSandbox) { Remove-Item Env:\KEITORA_CONFIG_HOME }

# ---- 3. The after state, at once --------------------------------------------------------------
& pwsh -NoProfile -File scripts\gpui-live-snapshot.ps1 -Out (Join-Path $t 'after.json') -HerdrFolders | Tee-Object (Join-Path $t 'after.txt')
& pwsh -NoProfile -File scripts\gpui-live-snapshot.ps1 (Join-Path $t 'before.json') (Join-Path $t 'after.json') | Tee-Object (Join-Path $t 'compare.txt')
$compare = $LASTEXITCODE
$watchedAfter = Get-Watched
$gitAfter = Get-GitState
$regAfter = Get-RegValues
$rowsAfter = Get-LaneRows 'after'
Save 'watched-after.json' $watchedAfter
Save 'git-after.json' $gitAfter
Save 'lane-rows-after.json' $rowsAfter

# ---- 4. The checks ----------------------------------------------------------------------------
if ($smoke -ne 0) { $findings.Add("the session smoke exited $smoke") }
if ($compare -ne 0) { $findings.Add('the live snapshot compare failed (see compare.txt)') }
foreach ($b in $watchedBefore) {
    $a = $watchedAfter | Where-Object { $_.path -eq $b.path }
    if (-not $a -or $a.hash -ne $b.hash) { $findings.Add("changed: $($b.path)") }
    elseif ($a.wal -ne $b.wal -or $a.shm -ne $b.shm) { Write-Host "noise (a live app's WAL): $($b.path)" }
}
foreach ($a in $watchedAfter) {
    if (-not ($watchedBefore | Where-Object { $_.path -eq $a.path })) { $findings.Add("appeared: $($a.path)") }
}
foreach ($k in 'status', 'head', 'index', 'headFile', 'log', 'agentDirs') {
    if ($gitBefore.$k -ne $gitAfter.$k) { $findings.Add("the worktree's git $k changed") }
}
if ($regBefore -ne $regAfter) { $findings.Add('a registry value (AutoRun or the preview AUMID) changed') }
if (($rowsBefore | ConvertTo-Json -Depth 5) -ne ($rowsAfter | ConvertTo-Json -Depth 5)) { $findings.Add("the lane's worktree_sessions rows changed") }
$leftover = @(Get-Process -Name 'keitora-herdr' -ErrorAction SilentlyContinue | Where-Object { $_.Path -and ((Resolve-Path $_.Path).Path -eq (Resolve-Path $HerdrBin).Path) })
if ($leftover.Count) { $findings.Add("a keitora-herdr from $HerdrBin still runs: $($leftover.Id -join ', ')") }
foreach ($p in $tauri) {
    if (-not (Get-Process -Id $p.Id -ErrorAction SilentlyContinue)) { $findings.Add("the user's Keitora (PID $($p.Id)) is gone") }
}
$logAfter = Get-TauriLog
$log = Join-Path $keitoraHome 'logs\keitora.log'
if ((Test-Path $log) -and $logAfter -gt $logBefore) {
    $fs = Open-Shared $log
    try {
        $fs.Seek($logBefore, 'Begin') | Out-Null
        $tail = [IO.StreamReader]::new($fs).ReadToEnd()
    } finally { $fs.Dispose() }
    $errors = @($tail -split "`n" | Where-Object { $_ -match ' ERROR ' })
    if ($errors.Count) { $findings.Add("the user's Keitora logged $($errors.Count) new ERROR line(s) (see tauri-errors.txt)"); $errors | Set-Content (Join-Path $t 'tauri-errors.txt') }
}

Write-Host "session-smoke exit $smoke; compare exit $compare; findings $($findings.Count)"
if (Test-Path $report) { Get-Content $report | Write-Host }
if ($findings.Count) {
    $findings | ForEach-Object { Write-Host "  - $_" }
    Stop-Run 'the live run left a finding: stop, report, and do not retry'
}

if (-not $Keep) {
    $kept = Join-Path $env:TEMP "keitora-gpui-live\$run.json"
    Copy-Item $report $kept
    Remove-Item -Recurse -Force $t
    Write-Host "clean; the scrubbed report is at $kept (the run folder, its backups and data folder deleted)"
}
