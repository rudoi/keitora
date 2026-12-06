# Dry-run CI on this Windows machine before pushing: every Windows-runnable step of
# .github/workflows/ci.yml and release-check.yml, in order, plus actionlint over the
# workflows.
#
#   pwsh scripts/ci-local.ps1                        # every job, cargo at -j 4
#   pwsh scripts/ci-local.ps1 -Only actionlint,fmt   # a subset (see -List)
#   pwsh scripts/ci-local.ps1 -Skip scripts -Jobs 8
#   pwsh scripts/ci-local.ps1 -PerfSmoke             # also the perf smoke (opens windows for minutes)
#
# Stops at the first failing step, prints a summary table, and exits 0 (all passed) or 1.
#
# What this can't tell you: the macOS and Linux legs (their apt packages, the non-Windows
# cfg twins, the runtime-shader build), the hosted image's fxc and window support, cache
# sizes. Those are only verified by a real GitHub run.
#
# Drift guard, both ways, per job: every mirrored command below must be a whole `run:` line
# of the job it names, and every `cargo`/`yarn` line of a mirrored job (and of the local
# composite actions it uses) must be mirrored here or listed in $notMirrored. Either miss and
# the script refuses to run.
#
# CI's cache-only env (CARGO_INCREMENTAL=0, CARGO_PROFILE_DEV_DEBUG=0) is deliberately not
# mirrored: it changes no result, and it would rebuild the shared target/ now and again on
# the next normal build. Nothing here touches herdr.

param(
    [ValidateRange(1, 64)][int]$Jobs = 4,
    [string[]]$Only = @(),
    [string[]]$Skip = @(),
    [switch]$PerfSmoke,
    [switch]$List
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

# Pinned actionlint: bump the version and the SHA-256 together (from the release's
# actionlint_<version>_checksums.txt).
$actionlintVersion = '1.7.12'
$actionlintSha256 = '6e7241b51e6817ea6a047693d8e6fed13b31819c9a0dd6c5a726e1592d22f6e9'

# The perf smoke's throwaway files: never tools/keitora-perf/baselines.json.
$perfDir = Join-Path $root 'target/ci-local/keitora-perf'
$perfBaselines = Join-Path $root 'target/ci-local/gpui-baselines.json'

# One row per CI step. File and Job say where its `run:` line lives; Cmd is that line, and
# Ci is the line instead when the local command differs (paths). Kind: cmd, or an internal step.
$ci = 'ci.yml'
$rc = 'release-check.yml'
$steps = @(
    @{ Job = 'actionlint'; Name = 'actionlint'; Kind = 'actionlint' }
    @{ File = $ci; Job = 'fmt'; Kind = 'cmd'; Cmd = 'cargo fmt --all --check' }
    @{ File = $ci; Job = 'rust-os'; Kind = 'cmd'; Cmd = 'cargo clippy --workspace --all-targets --locked -- -D warnings' }
    @{ File = $ci; Job = 'rust-os'; Kind = 'cmd'; Cmd = 'cargo test --workspace --locked' }
    @{ File = $ci; Job = 'rust-os'; Kind = 'cmd'; Cmd = 'cargo clippy --workspace --bins --locked -- -D warnings' }
    @{ File = $ci; Job = 'rust-os'; Kind = 'cmd'; Cmd = 'cargo clippy --workspace --all-targets --features keitora-harness/perf,keitora-harness/screenshot --locked -- -D warnings' }
    @{ File = $ci; Job = 'rust-os'; Kind = 'cmd'; Cmd = 'cargo test --workspace --lib --bins --features keitora-harness/perf,keitora-harness/screenshot --locked' }
    @{ File = $ci; Job = 'rust-term'; Kind = 'cmd'; Cmd = 'cargo clippy -p keitora-term --no-default-features --all-targets --locked -- -D warnings' }
    @{ File = $ci; Job = 'rust-term'; Kind = 'cmd'; Cmd = 'cargo test -p keitora-term --no-default-features --locked' }
    @{ File = $ci; Job = 'rust-term'; Kind = 'cmd'; Cmd = 'cargo check -p keitora-term --lib --target x86_64-pc-windows-msvc --locked' }
    @{ File = $ci; Job = 'rust-term'; Kind = 'cmd'; Cmd = 'cargo check -p keitora-term --lib --target x86_64-pc-windows-msvc --no-default-features --locked' }
    @{ File = $ci; Job = 'scripts'; Kind = 'cmd'; Cmd = 'yarn install --frozen-lockfile' }
    @{ File = $ci; Job = 'scripts'; Kind = 'cmd'; Cmd = 'yarn biome ci scripts vitest.config.ts' }
    @{ File = $ci; Job = 'scripts'; Kind = 'cmd'; Cmd = 'yarn tsc --noEmit' }
    @{ File = $ci; Job = 'scripts'; Kind = 'cmd'; Cmd = 'yarn test' }
    @{ File = $rc; Job = 'release-build'; Kind = 'cmd'; Cmd = 'cargo build --release --locked -p keitora-harness -p keitora-perf --features keitora-harness/perf' }
    @{ File = $rc; Job = 'release-build'; Name = 'perf smoke'; Kind = 'perf'; Optional = $true
       Ci = 'target/release/keitora-perf.exe --runs 1 --warmup 0 --no-confirm --update-baselines --baselines "$env:RUNNER_TEMP/gpui-baselines.json" --out "$env:RUNNER_TEMP/keitora-perf"' }
)

# `cargo`/`yarn` lines of mirrored jobs that deliberately don't run here, as
# 'file|job|line' = 'why'. Only steps that can't run on Windows belong here.
$notMirrored = @{}
$notMirrored['ci.yml|rust-os|cargo check -p keitora-harness --features perf --locked'] = 'macOS and Linux only'
$notMirrored['ci.yml|rust-os|cargo check -p keitora-loadgen -p keitora-probe-counters --all-features --locked'] = 'macOS and Linux only'
$notMirrored['ci.yml|rust-os|cargo check -p keitora-harness --features tracy --locked'] = 'macOS and Linux only'

function Get-StepName($s) { if ($s.Name) { $s.Name } else { $s.Cmd } }

# The `run:` lines of each job in a workflow, or of a composite action's steps (as one job
# named after the action's directory), with the local actions (`uses: ./...`) each job uses.
# pwsh ships no YAML module, so this reads the subset the repo's workflows use: one-line plain
# or quoted scalars and `|`/`>` block scalars (with chomping indicators). Block lines that are
# blank or shell comments are dropped; `>` blocks fold into one line.
function Read-RunLines([string]$path, [string]$actionJob) {
    $lines = @(Get-Content $path)
    $jobs = [ordered]@{}
    $job = $actionJob
    $inJobs = $false
    if ($job) { $jobs[$job] = @{ Runs = [Collections.Generic.List[string]]::new(); Uses = @() } }
    for ($i = 0; $i -lt $lines.Count; $i++) {
        $line = $lines[$i]
        if (-not $actionJob) {
            if ($line -match '^jobs:\s*$') { $inJobs = $true; continue }
            if ($line -match '^[^\s#]') { $inJobs = $false; continue }
            if ($inJobs -and $line -match '^  ([A-Za-z0-9_-]+):\s*$') {
                $job = $Matches[1]
                $jobs[$job] = @{ Runs = [Collections.Generic.List[string]]::new(); Uses = @() }
                continue
            }
            if (-not $inJobs) { continue }
        }
        if (-not $job) { continue }
        if ($line -match '^(\s*)(-\s+)?uses:\s*(\./\S+?)\s*$') { $jobs[$job].Uses += $Matches[3]; continue }
        if ($line -notmatch '^(\s*)(-\s+)?run:(?:\s+(.*))?$') { continue }
        $col = $line.IndexOf('run:')
        $value = if ($Matches[3]) { $Matches[3].TrimEnd() } else { '' }
        if ($value -match '^([|>])[-+0-9]*(\s+#.*)?$') {
            $folded = $Matches[1] -eq '>'
            $block = @()
            while ($i + 1 -lt $lines.Count) {
                $next = $lines[$i + 1]
                if ($next.Trim() -and ($next.Length - $next.TrimStart().Length) -le $col) { break }
                $block += $next.Trim()
                $i++
            }
            if ($folded) { $block = @(($block -join ' ') -replace '\s+', ' ') }
            foreach ($b in $block) { if ($b -and -not $b.StartsWith('#')) { $jobs[$job].Runs.Add($b.Trim()) } }
        }
        elseif ($value -match "^'(.*)'$") { $jobs[$job].Runs.Add(($Matches[1] -replace "''", "'")) }
        elseif ($value -match '^"(.*)"$') { $jobs[$job].Runs.Add(($Matches[1] -replace '\\"', '"' -replace '\\\\', '\')) }
        elseif ($value) { $jobs[$job].Runs.Add(($value -replace '\s+#.*$', '')) }
    }
    return $jobs
}

# Every run line a job executes: its own plus those of the local composite actions it uses.
function Get-JobRunLines([string]$file, [string]$job) {
    $wf = Read-RunLines (Join-Path $root ".github/workflows/$file")
    if (-not $wf.Contains($job)) { return $null }
    $all = @($wf[$job].Runs)
    foreach ($u in $wf[$job].Uses) {
        $dir = Join-Path $root ($u -replace '^\./', '')
        $action = Join-Path $dir 'action.yml'
        if (Test-Path $action) { $all += @((Read-RunLines $action $u)[$u].Runs) }
    }
    return , $all
}

function Test-Drift {
    $problems = @()
    $mirrored = @($steps | Where-Object { $_.File })
    foreach ($key in @($mirrored | ForEach-Object { "$($_.File)|$($_.Job)" } | Select-Object -Unique)) {
        $file, $job = $key -split '\|', 2
        $runs = Get-JobRunLines $file $job
        if ($null -eq $runs) { $problems += "job '$job' is no longer in $file"; continue }
        $mine = @($mirrored | Where-Object { $_.File -eq $file -and $_.Job -eq $job } |
            ForEach-Object { if ($_.Ci) { $_.Ci } else { $_.Cmd } })
        foreach ($m in $mine) {
            if ($runs -cnotcontains $m) { $problems += "mirrored but not a run line of $file/${job}: $m" }
        }
        foreach ($r in $runs) {
            if ($r -cnotmatch '^(cargo|yarn)(\s|$)') { continue }
            if (($mine -ccontains $r) -or $notMirrored.ContainsKey("$file|$job|$r")) { continue }
            $problems += "in $file/$job but not mirrored here: $r"
        }
    }
    return , $problems
}

# Downloads the pinned actionlint into target/ (gitignored, never system-wide), verifies its
# SHA-256 before extracting, and reuses a verified copy.
function Get-Actionlint {
    $dir = Join-Path $root "target/ci-local/tools/actionlint-$actionlintVersion"
    $exe = Join-Path $dir 'actionlint.exe'
    $zip = Join-Path $dir "actionlint_${actionlintVersion}_windows_amd64.zip"
    $verified = Join-Path $dir 'verified'
    if ((Test-Path $exe) -and (Test-Path $verified)) { return $exe }
    New-Item -ItemType Directory -Force $dir | Out-Null
    $url = "https://github.com/rhysd/actionlint/releases/download/v$actionlintVersion/actionlint_${actionlintVersion}_windows_amd64.zip"
    Write-Host "ci-local: downloading actionlint $actionlintVersion"
    Invoke-WebRequest -Uri $url -OutFile $zip -UseBasicParsing
    $hash = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
    if ($hash -ne $actionlintSha256) {
        Remove-Item -Force $zip
        throw "actionlint zip SHA-256 mismatch: got $hash, pinned $actionlintSha256"
    }
    Expand-Archive -Force -Path $zip -DestinationPath $dir
    Set-Content -Path $verified -Value $hash
    return $exe
}

function Invoke-Step($s) {
    switch ($s.Kind) {
        'actionlint' {
            $exe = Get-Actionlint
            & $exe | Out-Host
            return $LASTEXITCODE
        }
        'perf' {
            # Windows can't replace a running exe, and a stray instance skews the runs.
            $running = @(Get-Process -Name 'keitora-harness' -ErrorAction SilentlyContinue)
            if ($running.Count -gt 0) {
                Write-Host "ci-local: keitora-harness is running (PID $(($running | ForEach-Object Id) -join ', ')); close it first."
                return 2
            }
            # A throwaway baselines file: the smoke checks that every suite runs and
            # reports, it never compares numbers or touches the committed baselines.
            Remove-Item -Force -ErrorAction SilentlyContinue $perfBaselines
            & (Join-Path $root 'target/release/keitora-perf.exe') --runs 1 --warmup 0 --no-confirm --update-baselines --baselines $perfBaselines --out $perfDir | Out-Host
            return $LASTEXITCODE
        }
        default {
            $a = @($s.Cmd -split ' ')
            $rest = @(if ($a.Count -gt 1) { $a[1..($a.Count - 1)] })
            & $a[0] @rest | Out-Host
            return $LASTEXITCODE
        }
    }
}

# Which steps run.
$jobNames = @($steps | ForEach-Object { $_.Job } | Select-Object -Unique)
$Only = @($Only | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$Skip = @($Skip | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
foreach ($n in $Only + $Skip) {
    if ($jobNames -notcontains $n) { Write-Error "unknown job '$n' (jobs: $($jobNames -join ', '))" -ErrorAction Continue; exit 1 }
}
$selected = @($steps | Where-Object {
    (($Only.Count -eq 0) -or ($Only -contains $_.Job)) -and ($Skip -notcontains $_.Job) -and
    (-not $_.Optional -or $PerfSmoke)
})

if ($List) {
    foreach ($s in $steps) {
        $note = if ($s.Optional) { '  (only with -PerfSmoke)' } else { '' }
        Write-Host ("{0,-13} {1}{2}" -f $s.Job, (Get-StepName $s), $note)
    }
    exit 0
}

$drift = Test-Drift
if ($drift.Count -gt 0) {
    Write-Host 'ci-local: the workflows and this script disagree; update scripts/ci-local.ps1:'
    $drift | ForEach-Object { Write-Host "  $_" }
    exit 1
}

# CARGO_BUILD_JOBS is cargo's own -j, so the commands run exactly as the workflows spell them.
$savedEnv = @{ HUSKY = $env:HUSKY; CARGO_TERM_COLOR = $env:CARGO_TERM_COLOR; CARGO_BUILD_JOBS = $env:CARGO_BUILD_JOBS }
$env:HUSKY = '0'
$env:CARGO_TERM_COLOR = 'always'
$env:CARGO_BUILD_JOBS = "$Jobs"
$results = @()
$failed = $false
Push-Location $root
try {
    foreach ($s in $selected) {
        $name = Get-StepName $s
        Write-Host ''
        Write-Host "==> [$($s.Job)] $name" -ForegroundColor Cyan
        $timer = [Diagnostics.Stopwatch]::StartNew()
        try { $code = Invoke-Step $s } catch { Write-Host $_; $code = 1 }
        $timer.Stop()
        $ok = $code -eq 0
        $results += [pscustomobject]@{
            Job = $s.Job; Step = $name; Result = if ($ok) { 'pass' } else { "FAIL ($code)" }
            Time = '{0:hh\:mm\:ss}' -f $timer.Elapsed
        }
        if (-not $ok) { $failed = $true; break }
    }
}
finally {
    Pop-Location
    foreach ($k in $savedEnv.Keys) {
        if ($null -eq $savedEnv[$k]) { Remove-Item "env:$k" -ErrorAction SilentlyContinue }
        else { Set-Item -Path "env:$k" -Value $savedEnv[$k] }
    }
}

Write-Host ''
foreach ($r in $results) { Write-Host ('{0,-10} {1,8}  {2,-12} {3}' -f $r.Result, $r.Time, $r.Job, $r.Step) }
$notRun = $selected.Count - $results.Count
if ($notRun -gt 0) { Write-Host "ci-local: $notRun step(s) not run after the failure." }
Write-Host 'ci-local: not covered here (owed to a real CI run): macOS and Linux legs, the hosted image''s fxc and window support, cache sizes.'
if ($failed) { exit 1 }
exit 0
