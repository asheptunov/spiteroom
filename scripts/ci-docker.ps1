#!/usr/bin/env pwsh
$ErrorActionPreference = "Stop"

function Write-Err([string]$Message) {
    [Console]::Error.WriteLine($Message)
}

function Exit-Usage([string]$Message) {
    if ($Message) { Write-Err $Message }
    exit 2
}

function Exit-Blocked([string]$Message) {
    Write-Err "BLOCKED: $Message"
    exit 3
}

function Invoke-QuietOutput([string]$File, [string[]]$CommandArgs) {
    $oldPreference = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $out = & $File @CommandArgs 2>$null
        $status = $LASTEXITCODE
        return [pscustomobject]@{ Output = $out; Status = $status }
    } finally {
        $ErrorActionPreference = $oldPreference
    }
}

function Invoke-Passthru([string]$File, [string[]]$CommandArgs) {
    $oldPreference = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & $File @CommandArgs
        return $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $oldPreference
    }
}

function Invoke-Git([string[]]$GitArgs) {
    $out = & git @GitArgs 2>$null
    if ($LASTEXITCODE -ne 0) {
        Exit-Blocked "git $($GitArgs -join ' ') failed"
    }
    return $out
}

function Resolve-BodyFile([string]$Path) {
    if ($Path -match '^[.]git[\\/](.+)$') {
        $gitPath = Invoke-Git @('rev-parse', '--git-path', $Matches[1])
        $resolved = Resolve-Path -LiteralPath $gitPath -ErrorAction SilentlyContinue
    } else {
        $resolved = Resolve-Path -LiteralPath $Path -ErrorAction SilentlyContinue
    }
    if (-not $resolved) {
        Exit-Usage "explicit --pr-body-file is missing or unreadable: $Path"
    }
    $item = Get-Item -LiteralPath $resolved.Path
    if ($item.Length -eq 0) {
        Exit-Usage "explicit --pr-body-file is empty: $Path"
    }
    return $item.FullName
}

function Get-RepoKey([string]$RepoRoot) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($RepoRoot.ToLowerInvariant())
    $hash = $sha.ComputeHash($bytes)
    return -join ($hash[0..5] | ForEach-Object { $_.ToString('x2') })
}

function Get-GhToken() {
    if ($env:GH_TOKEN) { return $env:GH_TOKEN }
    $result = Invoke-QuietOutput gh @('auth', 'token')
    if ($result.Status -eq 0 -and $result.Output) { return ([string]$result.Output).Trim() }
    return $null
}

function Show-Usage() {
    @(
        'Usage:',
        '  scripts/ci-docker.ps1 [--rebuild] [--no-cache] [--branch-name NAME]',
        '                         [scripts/ci-local.sh args...]',
        '',
        'Docker-only options:',
        '  --rebuild       rebuild the local CI image before running',
        '  --no-cache      rebuild the image without Docker layer cache',
        '  --branch-name   synthetic branch name for detached HEAD runs',
        '',
        'All remaining arguments are forwarded to scripts/ci-local.sh. The wrapper',
        'requires a clean worktree, clones exact HEAD inside a Linux container, rewrites',
        '--pr-body-file to a read-only container mount, and exports reports to',
        '.ci-artifacts/<short-sha>/.'
    ) -join "`n" | Write-Output
}

$repoRoot = Invoke-Git @('rev-parse', '--show-toplevel')
Set-Location $repoRoot

$forward = New-Object System.Collections.Generic.List[string]
$jobs = New-Object System.Collections.Generic.List[string]
$rebuild = $false
$noCache = $false
$fast = $false
$list = $false
$bodyFile = $null
$branchNameOverride = $null

for ($i = 0; $i -lt $args.Count; $i++) {
    $arg = $args[$i]
    switch ($arg) {
        '--help' { Show-Usage; exit 0 }
        '-h' { Show-Usage; exit 0 }
        '--rebuild' { $rebuild = $true; continue }
        '--no-cache' { $noCache = $true; $rebuild = $true; continue }
        '--branch-name' {
            if ($i + 1 -ge $args.Count -or [string]::IsNullOrWhiteSpace($args[$i + 1])) {
                Exit-Usage "--branch-name requires a value"
            }
            $branchNameOverride = $args[$i + 1]
            $i++
            continue
        }
        '--pr-body-file' {
            if ($i + 1 -ge $args.Count -or [string]::IsNullOrWhiteSpace($args[$i + 1])) {
                Exit-Usage "--pr-body-file requires a path"
            }
            $bodyFile = $args[$i + 1]
            $forward.Add('--pr-body-file')
            $forward.Add('__RPE_BODY_FILE__')
            $i++
            continue
        }
        '--fast' { $fast = $true; $forward.Add($arg); continue }
        '--list' { $list = $true; $forward.Add($arg); continue }
        '--base' {
            if ($i + 1 -ge $args.Count) { Exit-Usage "--base requires a ref" }
            $forward.Add($arg); $forward.Add($args[$i + 1]); $i++; continue
        }
        '--pr-title' {
            if ($i + 1 -ge $args.Count) { Exit-Usage "--pr-title requires a title" }
            $forward.Add($arg); $forward.Add($args[$i + 1]); $i++; continue
        }
        default {
            $forward.Add($arg)
            if ($arg -in @('test', 'parity', 'bench', 'lint', 'quick-test', 'transcripts', 'deny', 'gate')) {
                $jobs.Add($arg)
            }
        }
    }
}

$dirty = & git status --porcelain=v1 --untracked-files=normal
if ($LASTEXITCODE -ne 0) { Exit-Blocked "git status failed" }
if ($dirty) {
    Write-Err "Docker local CI requires a clean worktree. Use native --fast for dirty iteration, or commit/stash first."
    $dirty | ForEach-Object { Write-Err $_ }
    exit 3
}

$sha = Invoke-Git @('rev-parse', 'HEAD')
$shortSha = Invoke-Git @('rev-parse', '--short=12', 'HEAD')
$branch = & git symbolic-ref --quiet --short HEAD 2>$null
if ($LASTEXITCODE -ne 0) {
    if (-not $branchNameOverride) {
        Exit-Blocked "detached HEAD; pass --branch-name <name> for a synthetic in-container branch"
    }
    $branch = $branchNameOverride
} elseif ($branchNameOverride) {
    $branch = $branchNameOverride
}
$origin = & git config --get remote.origin.url
if ($LASTEXITCODE -ne 0 -or -not $origin) { Exit-Blocked "remote.origin.url is not configured" }

$gitCommon = Invoke-Git @('rev-parse', '--git-common-dir')
if (-not [System.IO.Path]::IsPathRooted($gitCommon)) {
    $gitCommon = Join-Path $repoRoot $gitCommon
}
$gitCommon = (Resolve-Path -LiteralPath $gitCommon).Path

if ($bodyFile) {
    $resolvedBody = Resolve-BodyFile $bodyFile
    for ($i = 0; $i -lt $forward.Count; $i++) {
        if ($forward[$i] -eq '__RPE_BODY_FILE__') { $forward[$i] = '/ci/pr-body.md' }
    }
}

$fullRun = (-not $list) -and (-not $fast) -and ($jobs.Count -eq 0)
$needsFixtures = $fullRun -or @($jobs | Where-Object { $_ -in @('test', 'parity', 'bench') }).Count -gt 0
$oldToken = $env:GH_TOKEN
$setTemporaryToken = $false
if ($needsFixtures) {
    $token = Get-GhToken
    if (-not $token) {
        Exit-Blocked "fixture jobs need GH_TOKEN or an authenticated gh on the host"
    }
    if (-not $env:GH_TOKEN) {
        $env:GH_TOKEN = $token
        $setTemporaryToken = $true
    }
}

try {
    $dockerResult = Invoke-QuietOutput docker @('version', '--format', '{{.Server.Os}}')
    if ($dockerResult.Status -ne 0) { Exit-Blocked "Docker Desktop is not available; install/start Docker Desktop in Linux-container mode" }
    $dockerOs = ([string]$dockerResult.Output).Trim()
    if ($dockerOs -ne 'linux') { Exit-Blocked "Docker Desktop must be in Linux-container mode, got '$dockerOs'" }

    $repoKey = Get-RepoKey $repoRoot
    $image = "raw-photo-editor-ci:$repoKey"
    $containerName = "rpe-ci-$repoKey"
    $psResult = Invoke-QuietOutput docker @('ps', '-a', '--format', '{{.Names}}')
    if ($psResult.Status -ne 0) { Exit-Blocked "Docker Desktop is not available; cannot list containers" }
    $existing = @($psResult.Output | Where-Object { $_ -eq $containerName })
    if ($existing) { Exit-Blocked "another Docker local CI container is present: $containerName" }

    $imageResult = Invoke-QuietOutput docker @('image', 'inspect', $image)
    if ($rebuild -or $imageResult.Status -ne 0) {
        $buildArgs = @('build', '--file', 'docker/ci/Dockerfile', '--tag', $image)
        if ($noCache) { $buildArgs += '--no-cache' }
        $buildArgs += $repoRoot
        $buildStatus = Invoke-Passthru docker $buildArgs
        if ($buildStatus -ne 0) { exit $buildStatus }
    }

    $artifactDir = Join-Path $repoRoot ".ci-artifacts/$shortSha"
    New-Item -ItemType Directory -Force $artifactDir | Out-Null

    $volPrefix = "rpe-ci-$repoKey"
    $runArgs = @(
        'run', '--rm', '--name', $containerName,
        '--mount', "type=bind,source=$gitCommon,target=/git-common,readonly",
        '--mount', "type=bind,source=$artifactDir,target=/ci-artifacts",
        '--mount', "type=volume,source=$volPrefix-cargo-registry,target=/cargo/registry",
        '--mount', "type=volume,source=$volPrefix-cargo-git,target=/cargo/git",
        '--mount', "type=volume,source=$volPrefix-target,target=/target",
        '--mount', "type=volume,source=$volPrefix-samples,target=/samples-cache",
        '--env', "RPE_HOST_SHA=$sha",
        '--env', "RPE_HOST_BRANCH=$branch",
        '--env', "RPE_HOST_ORIGIN_URL=$origin",
        '--env', 'GITHUB_REPOSITORY=asheptunov/raw-photo-editor',
        '--env', 'CARGO_HOME=/cargo',
        '--env', 'CARGO_TARGET_DIR=/target',
        '--env', 'RPE_CI_ARTIFACT_DIR=/ci-artifacts'
    )
    if ($needsFixtures) { $runArgs += @('--env', 'GH_TOKEN') }
    if ($bodyFile) { $runArgs += @('--mount', "type=bind,source=$resolvedBody,target=/ci/pr-body.md,readonly") }

    $containerScript = @(
        'set -euo pipefail',
        'mkdir -p /work',
        'git clone --no-local /git-common /work/repo',
        'cd /work/repo',
        'git for-each-ref refs/remotes/origin | while read -r _ _ refname; do ref=${refname#refs/remotes/origin/}; [ "$ref" = HEAD ] && continue; git show-ref --verify --quiet "refs/heads/$ref" || git branch "$ref" "origin/$ref" >/dev/null 2>&1 || true; done',
        'git checkout -B "$RPE_HOST_BRANCH" "$RPE_HOST_SHA"',
        'git remote set-url origin "$RPE_HOST_ORIGIN_URL"',
        'rm -rf samples',
        'ln -s /samples-cache samples',
        'git status --short --branch',
        'exec bash scripts/ci-local.sh "$@"'
    ) -join "`n"
    $runArgs += @($image, 'bash', '-lc', $containerScript, 'ci-local')
    $runArgs += $forward
    $runStatus = Invoke-Passthru docker $runArgs
    exit $runStatus
}
finally {
    if ($setTemporaryToken) { $env:GH_TOKEN = $oldToken }
}
