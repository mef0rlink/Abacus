param(
    [string]$OutDir = "",
    [switch]$SkipInstallProbe
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Resolve-Python {
    if (Get-Command python -ErrorAction SilentlyContinue) {
        return @{ Exe = "python"; Prefix = @() }
    }
    if (Get-Command py -ErrorAction SilentlyContinue) {
        return @{ Exe = "py"; Prefix = @("-3") }
    }
    throw "Python 3 not found in PATH (required for invariants and release verification)"
}

function Invoke-Py {
    param([string[]]$ScriptArgs)
    $pyInfo = Resolve-Python
    & $pyInfo.Exe @($pyInfo.Prefix + $ScriptArgs)
    if ($LASTEXITCODE -ne 0) {
        throw "Python step failed ($($ScriptArgs -join ' ')) with exit code $LASTEXITCODE"
    }
}

Write-Host "=== 0. Release Verifier Self-Test & Version Consistency ==="
$pyInfo = Resolve-Python
Invoke-Py @("scripts/verify-release-artifacts.py", "--self-test")
$verJson = (& $pyInfo.Exe @($pyInfo.Prefix + @("scripts/verify-release-artifacts.py", "check-versions", "--root", ".")))
if ($LASTEXITCODE -ne 0) { throw "Version consistency check failed" }
$verMeta = $verJson | ConvertFrom-Json
$version = [string]$verMeta.version

$shortSha = "nogit"
$dirtyFlag = "0"
if (Get-Command git -ErrorAction SilentlyContinue) {
    $gitSha = (& git rev-parse --short=12 HEAD 2>$null)
    if ($LASTEXITCODE -eq 0 -and $gitSha) {
        $shortSha = $gitSha.Trim()
    }
    $gitStatus = (& git status --porcelain 2>$null)
    if ($LASTEXITCODE -eq 0 -and $gitStatus) {
        $dirtyFlag = "1"
    }
}

if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = "target/release/dist-windows/$version-$shortSha"
}
if (Test-Path $OutDir) {
    $existingItems = @(Get-ChildItem -Path $OutDir -Force)
    if ($existingItems.Count -gt 0) {
        throw "Output directory '$OutDir' is not empty; refusing to mix artifacts across builds."
    }
}

# Strict S01 build order: build & test frontend before any Rust desktop build/test.
Write-Host "=== 1. Frontend Build & Test ==="
npm --prefix web ci
if ($LASTEXITCODE -ne 0) { throw "npm ci failed" }

npm --prefix web run build
if ($LASTEXITCODE -ne 0) { throw "web build failed" }

npm --prefix web test
if ($LASTEXITCODE -ne 0) { throw "web test failed" }

$webBytes = (Get-ChildItem -Path "web/dist" -Recurse -File | Measure-Object -Property Length -Sum).Sum
Write-Host "web/dist uncompressed size: $webBytes bytes (limit: 307200 bytes)"
if ($webBytes -gt 307200) {
    throw "web/dist exceeds 300 KB hard limit ($webBytes > 307200)"
}

Write-Host "=== 2. Static Invariants, Format, Clippy & Workspace Tests ==="
if (-not $env:OPENSSL_SRC_PERL -and (Test-Path "C:\Strawberry\perl\bin\perl.exe")) {
    $env:OPENSSL_SRC_PERL = "C:\Strawberry\perl\bin\perl.exe"
}

cargo fetch --locked
if ($LASTEXITCODE -ne 0) { throw "cargo fetch failed" }

Invoke-Py @("scripts/check-invariants.py", "--root", ".")
Invoke-Py @("scripts/check-invariants.py", "--self-test")

cargo fmt --all -- --check
if ($LASTEXITCODE -ne 0) { throw "cargo fmt check failed" }

cargo clippy --locked --workspace --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { throw "cargo clippy failed" }

cargo test --locked --workspace
if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }

Write-Host "=== 3. Preflight Bundle Cleanliness & Release Build ==="
$nsisDir = "target/release/bundle/nsis"
Invoke-Py @("scripts/verify-release-artifacts.py", "preflight-bundle", "--bundle-dir", $nsisDir)

$buildStartEpoch = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()

cargo build --locked --release -p abacus-desktop
if ($LASTEXITCODE -ne 0) { throw "release build failed" }

npx --yes @tauri-apps/cli@2 build --bundles nsis --no-binary-patching -- --locked
if ($LASTEXITCODE -ne 0) { throw "tauri nsis bundle failed" }

$candidateExes = @()
if (Test-Path "target/release/abacus-desktop.exe") { $candidateExes += "target/release/abacus-desktop.exe" }
if (Test-Path "target/release/Abacus.exe") { $candidateExes += "target/release/Abacus.exe" }
if ($candidateExes.Count -ne 1) {
    throw "Expected exactly 1 release executable under target/release/, found $($candidateExes.Count): $($candidateExes -join ', ')"
}
$exePath = $candidateExes[0]

Write-Host "=== 4. Stage Portable & Verify All Release Artifacts ==="
$stageRoot = Join-Path $env:TEMP ("abacus-portable-stage-" + [guid]::NewGuid().ToString("N"))
$portableStage = Join-Path $stageRoot "Abacus-Portable-x64"
try {
    New-Item -ItemType Directory -Force -Path $portableStage | Out-Null
    Copy-Item $exePath (Join-Path $portableStage "Abacus.exe")
    Copy-Item "README.md" (Join-Path $portableStage "README.md")

    Invoke-Py @(
        "scripts/verify-release-artifacts.py",
        "verify-build",
        "--root", ".",
        "--exe", $exePath,
        "--nsis-dir", $nsisDir,
        "--web-dist", "web/dist",
        "--portable-stage", $portableStage,
        "--out-dir", $OutDir,
        "--build-start-epoch", "$buildStartEpoch",
        "--commit", $shortSha,
        "--dirty", $dirtyFlag,
        "--expected-arch", "x64"
    )
}
finally {
    if (Test-Path $stageRoot) {
        Remove-Item -Recurse -Force $stageRoot
    }
}

Invoke-Py @(
    "scripts/verify-release-artifacts.py",
    "verify-checksums",
    "--dir", $OutDir,
    "--file", (Join-Path $OutDir "checksums.txt")
)

$setupExe = Join-Path $OutDir "Abacus-Setup-x64.exe"
$releaseManifest = Join-Path $OutDir "release-manifest.json"
$installedManifest = Join-Path $OutDir "installed-manifest.json"

if (-not $SkipInstallProbe) {
    Write-Host "=== 5. Isolated Silent Install, Footprint & Uninstall Probe ==="
    $setupExeAbs = (Resolve-Path $setupExe).Path
    $probeRoot = Join-Path $env:TEMP ("abacus-install-probe-" + [guid]::NewGuid().ToString("N"))
    $probeInstallDir = Join-Path $probeRoot "app"
    $probeUninstallerCopy = Join-Path $probeRoot "abacus-uninstall-probe.exe"
    try {
        New-Item -ItemType Directory -Force -Path $probeRoot | Out-Null
        $instProc = Start-Process -FilePath $setupExeAbs -ArgumentList "/S /D=$probeInstallDir" -Wait -PassThru
        if ($instProc.ExitCode -ne 0) {
            throw "Silent NSIS install failed with exit code $($instProc.ExitCode)"
        }

        Invoke-Py @(
            "scripts/verify-release-artifacts.py",
            "verify-install",
            "--install-dir", $probeInstallDir,
            "--manifest-out", $installedManifest,
            "--release-manifest", $releaseManifest
        )

        $uninstallers = @(Get-ChildItem -Path $probeInstallDir -Filter "*uninstall*.exe" -File)
        if ($uninstallers.Count -ne 1) {
            throw "Expected exactly 1 uninstaller in '$probeInstallDir', found $($uninstallers.Count)"
        }
        Copy-Item $uninstallers[0].FullName $probeUninstallerCopy -Force
        $uninstProc = Start-Process -FilePath $probeUninstallerCopy -ArgumentList "/S _?=$probeInstallDir" -Wait -PassThru
        if ($uninstProc.ExitCode -ne 0) {
            throw "Silent NSIS uninstall failed with exit code $($uninstProc.ExitCode)"
        }

        Invoke-Py @(
            "scripts/verify-release-artifacts.py",
            "verify-uninstall",
            "--install-dir", $probeInstallDir,
            "--release-manifest", $releaseManifest
        )
    }
    finally {
        if (Test-Path $probeRoot) {
            Remove-Item -Recurse -Force $probeRoot
        }
    }
}
else {
    Write-Host "=== 5. Install Probe Skipped (-SkipInstallProbe) ==="
}

Write-Host "Windows build and release artifact gates PASSED -> $OutDir"
