# Interleaved old-vs-new perf A/B: tells real drift apart from load noise.
#
#   pwsh scripts/perf-ab.ps1 -OldRoot D:/scratch/ab-old
#   pwsh scripts/perf-ab.ps1 -OldRoot D:/scratch/ab-old -Rounds 6 -Out target/perf-ab-6
#   pwsh scripts/perf-ab.ps1 -AggregateOnly -OldRoot unused -Out target/perf-ab
#
# Run it from the repo root, on a quiet machine (no agents, builds or games), under pwsh.
# It builds two scratch worktrees, so it needs a drive with room for two cargo target/
# folders (it refuses under 30 GB free):
#
#   old  <OldRoot>  the revision given by -OldRev (default bb182562, the GPUI-era app),
#                   built as keitora-gpui + keitora-gpui-perf
#   new  <NewRoot>  `git merge-base HEAD main`, built as keitora-harness + keitora-perf
#
# The checkout the script runs from is never built or measured, so the result stays "main
# without this branch's code" however far the branch has moved. Both runners get an empty
# baselines file, so neither real baselines file is read or written.
#
# It then runs -Rounds + 1 pairs of the default suites, one run per suite per side, with
# the side order alternating (even pairs old first). pair-00 is a discarded warm-up that
# stays on disk. The pair outputs are aggregated into <Out>/ab.json and <Out>/ab.md: per
# (suite, metric) the old and new medians, the delta, a verdict (drift when the delta is
# over 10% and above the unit's noise floor, else same), pair agreement and whether a drift
# survives (agreement of at least 7 pairs).
#
# -OldRoot  where the old worktree goes; required, must not exist (ignored by -AggregateOnly)
# -NewRoot  where the merge-base worktree goes; default <OldRoot>-new, must not exist
# -OldRev   revision for the old side (default bb182562)
# -Rounds   counted pairs, 1..20 (default 10)
# -Out      raw outputs (default target/perf-ab); must not exist or be empty
# -Keep     keep both worktrees afterwards
# -AggregateOnly  rebuild ab.json and ab.md from the pair-* folders already in -Out, with
#                 no preflight, worktrees, builds or runs; every pair-NN with NN >= 1 counts
#
# Exit: 0 done, 2 refused or broken (a failed build, a failed run); raw outputs are not
# committed (target/ is ignored).

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$OldRoot,
    [string]$NewRoot,
    [string]$OldRev = 'bb182562',
    [ValidateRange(1, 20)][int]$Rounds = 10,
    [string]$Out = 'target/perf-ab',
    [switch]$Keep,
    [switch]$AggregateOnly
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$inv = [System.Globalization.CultureInfo]::InvariantCulture
$exe = if ($IsWindows) { '.exe' } else { '' }
$MinFreeBytes = 30GB
$AgreementNeeded = 7
$DriftPercent = 10

# Noise floor per unit label. The source of truth is `Unit::floor` (with `Unit::label` for
# the labels) in tools/keitora-perf/src/suites.rs: keep every unit here in step with it.
# summary.json labels both kinds of milliseconds "ms", so the startup-class (`StartupMs`)
# paths are listed: the startup and board-show times and every startup phase.
$StartupPaths = @('startup.first_frame_ms', 'startup.loaded_ms', 'board.first_show_ms')
function Get-NoiseFloor([string]$Unit, [string]$Metric) {
    switch ($Unit) {
        'ms' {
            $startup = ($StartupPaths -contains $Metric) -or $Metric.StartsWith('startup.phases.')
            if ($startup) { return 15.0 } else { return 0.05 }
        }
        'MiB' { return 1.0 }
        '%cpu' { return 1.0 }
        '/s' { return 5.0 }
        'MiB/min' { return 0.5 }
        'count' { return 0.5 }
        default { return 0.0 }
    }
}

function Get-Median([double[]]$Values) {
    $s = @($Values | Sort-Object)
    $n = $s.Count
    if ($n -eq 0) { return $null }
    if ($n % 2 -eq 1) { return [double]$s[($n - 1) / 2] }
    return ([double]$s[$n / 2 - 1] + [double]$s[$n / 2]) / 2
}

# Pure aggregation. $Pairs is an array of objects { Old; New } holding the parsed
# summary.json of each counted pair. Returns one row per (suite, metric) present on both
# sides, drift rows first.
function Get-AbRows($Pairs) {
    $table = @{}
    $units = @{}
    $side = @('Old', 'New')
    foreach ($pair in $Pairs) {
        foreach ($which in $side) {
            foreach ($m in @($pair.$which.metrics)) {
                $key = "$($m.suite)`t$($m.metric)"
                if (-not $table.ContainsKey($key)) { $table[$key] = @{ Old = @(); New = @() } }
                # A row with no runs has no value; it must not read as 0.
                if ($null -eq $m.runs -or @($m.runs).Count -eq 0) { continue }
                $table[$key].$which += , [double]@($m.runs)[0]
                $units[$key] = [string]$m.unit
            }
        }
    }
    $rows = foreach ($key in $table.Keys) {
        $v = $table[$key]
        # Only metrics seen on both sides, with a value from every counted pair.
        if ($v.Old.Count -eq 0 -or $v.New.Count -ne $v.Old.Count -or $v.New.Count -ne @($Pairs).Count) { continue }
        $suite, $metric = $key -split "`t", 2
        $unit = $units[$key]
        $oldMed = Get-Median $v.Old
        $newMed = Get-Median $v.New
        $diff = $newMed - $oldMed
        $delta = if ($oldMed -eq 0) { $null } else { $diff / [math]::Abs($oldMed) * 100 }
        $floor = Get-NoiseFloor $unit $metric
        $isDrift = ($null -ne $delta) -and ([math]::Abs($delta) -gt $DriftPercent) -and ([math]::Abs($diff) -gt $floor)
        # A zero old median has no percentage, so it never reads as drift.
        # Agreement: pairs whose new value sits on the same side of the old value as the
        # median delta. Ties disagree.
        $dir = [math]::Sign($diff)
        $agree = 0
        $n = [math]::Min($v.Old.Count, $v.New.Count)
        for ($i = 0; $i -lt $n; $i++) {
            $d = [math]::Sign($v.New[$i] - $v.Old[$i])
            if ($dir -ne 0 -and $d -eq $dir) { $agree++ }
        }
        [pscustomobject]@{
            suite     = $suite
            metric    = $metric
            unit      = $unit
            old       = $oldMed
            new       = $newMed
            delta_pct = $delta
            verdict   = if ($isDrift) { 'drift' } else { 'same' }
            agreement = $agree
            pairs     = $n
            survives  = if ($isDrift -and $agree -ge $AgreementNeeded) { 'yes' } else { 'no' }
        }
    }
    return @($rows | Sort-Object @{ Expression = { if ($_.verdict -eq 'drift') { 0 } else { 1 } } }, suite, metric)
}

function Format-Num($x) {
    if ($null -eq $x) { return 'n/a' }
    return ([double]$x).ToString('0.###', $inv)
}

function Format-AbMarkdown($Rows) {
    $lines = @(
        '| suite | metric | unit | old median | new median | delta % | verdict | agreement | survives |',
        '|---|---|---|---|---|---|---|---|---|'
    )
    foreach ($r in $Rows) {
        $d = if ($null -eq $r.delta_pct) { 'n/a' } else { ([double]$r.delta_pct).ToString('+0.0;-0.0;0.0', $inv) }
        $lines += "| $($r.suite) | $($r.metric) | $($r.unit) | $(Format-Num $r.old) | $(Format-Num $r.new) | $d | $($r.verdict) | $($r.agreement)/$($r.pairs) | $($r.survives) |"
    }
    return ($lines -join "`n") + "`n"
}

# Write ab.json and ab.md from the pair-NN folders under $OutDir (NN >= 1).
function Write-AbOutputs([string]$OutDir) {
    $dirs = @(Get-ChildItem -LiteralPath $OutDir -Directory -Filter 'pair-*' |
        Where-Object { $_.Name -match '^pair-(\d+)$' -and [int]$Matches[1] -ge 1 } |
        Sort-Object Name)
    if ($dirs.Count -eq 0) { throw "no pair-01.. folders under $OutDir" }
    $pairs = foreach ($d in $dirs) {
        $o = Join-Path $d.FullName 'old/summary.json'
        $n = Join-Path $d.FullName 'new/summary.json'
        foreach ($f in @($o, $n)) {
            if (-not (Test-Path -LiteralPath $f)) { throw "missing $f" }
        }
        [pscustomobject]@{
            Old = Get-Content -LiteralPath $o -Raw | ConvertFrom-Json
            New = Get-Content -LiteralPath $n -Raw | ConvertFrom-Json
        }
    }
    $rows = Get-AbRows $pairs
    $suitesOf = { param($side) @($pairs | ForEach-Object { @($_.$side.metrics) } | ForEach-Object { $_.suite } | Sort-Object -Unique) }
    $oldSuites = & $suitesOf 'Old'
    $newSuites = & $suitesOf 'New'
    $meta = $null
    $metaPath = Join-Path $OutDir 'meta.json'
    if (Test-Path -LiteralPath $metaPath) { $meta = Get-Content -LiteralPath $metaPath -Raw | ConvertFrom-Json }
    $doc = [ordered]@{
        old_sha        = if ($meta) { $meta.old_sha } else { $null }
        new_sha        = if ($meta) { $meta.new_sha } else { $null }
        pairs          = $dirs.Count
        rows           = @($rows)
        new_only_suites = @($newSuites | Where-Object { $oldSuites -notcontains $_ })
        old_only_suites = @($oldSuites | Where-Object { $newSuites -notcontains $_ })
    }
    $doc | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $OutDir 'ab.json') -Encoding utf8
    $md = Format-AbMarkdown $rows
    Set-Content -LiteralPath (Join-Path $OutDir 'ab.md') -Value $md -Encoding utf8 -NoNewline
    return $md
}

function Resolve-Full([string]$Path) {
    return [System.IO.Path]::GetFullPath($Path, (Get-Location).ProviderPath)
}

function Stop-Ab([string]$Message) {
    Write-Error $Message -ErrorAction Continue
    exit 2
}

# Free bytes on the volume holding $Path (the longest matching mount point, so it works on
# drive letters and mount points alike).
function Get-FreeBytes([string]$Path) {
    $full = Resolve-Full $Path
    $best = $null
    foreach ($d in [System.IO.DriveInfo]::GetDrives()) {
        if (-not $d.IsReady) { continue }
        $r = $d.RootDirectory.FullName
        if ($full.StartsWith($r, [System.StringComparison]::OrdinalIgnoreCase)) {
            if ($null -eq $best -or $r.Length -gt $best.RootDirectory.FullName.Length) { $best = $d }
        }
    }
    if ($null -eq $best) { return [long]::MaxValue }
    return $best.AvailableFreeSpace
}

$repo = (Get-Location).ProviderPath
if (-not (Test-Path -LiteralPath (Join-Path $repo 'tools/keitora-perf/Cargo.toml'))) {
    Stop-Ab 'run perf-ab.ps1 from the repo root (tools/keitora-perf/Cargo.toml not found).'
}
$outDir = Resolve-Full $Out

if ($AggregateOnly) {
    if (-not (Test-Path -LiteralPath $outDir)) { Stop-Ab "-Out $outDir does not exist." }
    Write-Host (Write-AbOutputs $outDir)
    exit 0
}

# --- Preflight: everything that can refuse runs before any side effect. ---------------
$oldRoot = Resolve-Full $OldRoot
$newRoot = if ($NewRoot) { Resolve-Full $NewRoot } else { "$oldRoot-new" }
if (Test-Path -LiteralPath $oldRoot) { Stop-Ab "-OldRoot $oldRoot already exists; pass a path that does not exist." }
if (Test-Path -LiteralPath $newRoot) { Stop-Ab "-NewRoot $newRoot already exists; pass a path that does not exist." }
if ($oldRoot -eq $newRoot) { Stop-Ab '-OldRoot and -NewRoot must differ.' }
if ((Test-Path -LiteralPath $outDir) -and @(Get-ChildItem -LiteralPath $outDir -Force).Count -gt 0) {
    Stop-Ab "-Out $outDir is not empty."
}

$running = @(Get-Process -Name 'keitora-harness', 'keitora-gpui' -ErrorAction SilentlyContinue)
if ($running.Count -gt 0) {
    $pids = ($running | ForEach-Object { "$($_.ProcessName) $($_.Id)" }) -join ', '
    Stop-Ab "close these first ($pids); a running keitora-app is fine."
}

$oldSha = (git rev-parse --verify "$OldRev^{commit}" 2>$null)
if ($LASTEXITCODE -ne 0 -or -not $oldSha) { Stop-Ab "git cannot resolve -OldRev $OldRev to a commit." }
$newSha = (git merge-base HEAD main 2>$null)
if ($LASTEXITCODE -ne 0 -or -not $newSha) { Stop-Ab 'git merge-base HEAD main does not resolve.' }

$free = Get-FreeBytes $oldRoot
if ($free -lt $MinFreeBytes) {
    Stop-Ab ("only {0:N1} GB free for -OldRoot; need at least 30 GB." -f ($free / 1GB))
}
$freeNew = Get-FreeBytes $newRoot
if ($freeNew -lt $MinFreeBytes) {
    Stop-Ab ("only {0:N1} GB free for -NewRoot; need at least 30 GB." -f ($freeNew / 1GB))
}

# --- Side effects start here. ----------------------------------------------------------
$created = @()
$code = 0
try {
    New-Item -ItemType Directory -Force $outDir | Out-Null
    @{ old_sha = $oldSha; new_sha = $newSha } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $outDir 'meta.json') -Encoding utf8

    git worktree add --detach $oldRoot $oldSha
    if ($LASTEXITCODE -ne 0) { throw "git worktree add $oldRoot failed" }
    $created += $oldRoot
    git worktree add --detach $newRoot $newSha
    if ($LASTEXITCODE -ne 0) { throw "git worktree add $newRoot failed" }
    $created += $newRoot

    $failNote = 'Remaining step: record the failed A/B and the reason in results.md, then go to the re-baseline.'

    # Old build. Each build's target/ lives inside its own worktree.
    $oldLog = Join-Path $outDir 'build-old.log'
    Push-Location $oldRoot
    try {
        cargo build --release -p keitora-gpui -p keitora-gpui-perf --features keitora-gpui/perf *>&1 | Tee-Object -FilePath $oldLog
        $bc = $LASTEXITCODE
    }
    finally { Pop-Location }
    if ($bc -ne 0) {
        Write-Error "old build failed (exit $bc); log: $oldLog. $failNote" -ErrorAction Continue
        exit 2
    }

    # New build (the perf.ps1 line, default jobs).
    $newLog = Join-Path $outDir 'build-new.log'
    Push-Location $newRoot
    try {
        cargo build --release -p keitora-harness -p keitora-perf --features keitora-harness/perf *>&1 | Tee-Object -FilePath $newLog
        $bc = $LASTEXITCODE
    }
    finally { Pop-Location }
    if ($bc -ne 0) {
        Write-Error "new build failed (exit $bc); log: $newLog. $failNote" -ErrorAction Continue
        exit 2
    }

    $empty = Join-Path $outDir 'empty-baselines.json'
    '{"suites": {}}' | Set-Content -LiteralPath $empty -Encoding utf8

    $oldBin = Join-Path $oldRoot "target/release/gpui-perf$exe"
    $newBin = Join-Path $newRoot "target/release/keitora-perf$exe"
    $sides = @{
        old = @{ Bin = $oldBin; Cwd = $oldRoot }
        new = @{ Bin = $newBin; Cwd = $newRoot }
    }

    for ($i = 0; $i -le $Rounds; $i++) {
        $name = 'pair-{0:D2}' -f $i
        $pairDir = Join-Path $outDir $name
        New-Item -ItemType Directory -Force $pairDir | Out-Null
        $order = if ($i % 2 -eq 0) { @('old', 'new') } else { @('new', 'old') }
        foreach ($s in $order) {
            Write-Host "== $name $s =="
            Push-Location $sides[$s].Cwd
            try {
                & $sides[$s].Bin --runs 1 --warmup 0 --no-confirm --baselines $empty --out (Join-Path $pairDir $s)
                $rc = $LASTEXITCODE
            }
            finally { Pop-Location }
            if ($rc -ne 0) {
                Write-Error "$name $s run failed (exit $rc): $($sides[$s].Bin); a broken run is not noise, stopping." -ErrorAction Continue
                exit 2
            }
        }
    }

    Write-Host (Write-AbOutputs $outDir)
}
finally {
    if (-not $Keep) {
        foreach ($root in $created) {
            git worktree remove --force $root
        }
        if ($created.Count -gt 0) { git worktree prune }
    }
}
exit $code
