$ErrorActionPreference = "Stop"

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

python scripts/check-invariants.py --root .
if ($LASTEXITCODE -ne 0) { throw "check-invariants failed" }

python scripts/check-invariants.py --self-test
if ($LASTEXITCODE -ne 0) { throw "check-invariants self-test failed" }

cargo fmt --all -- --check
if ($LASTEXITCODE -ne 0) { throw "cargo fmt check failed" }

cargo clippy --locked --workspace --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { throw "cargo clippy failed" }

cargo test --locked --workspace
if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }

Write-Host "=== 3. Release Build & NSIS Installer ==="
cargo build --locked --release -p abacus-desktop
if ($LASTEXITCODE -ne 0) { throw "release build failed" }

npx --yes @tauri-apps/cli@2 build --bundles nsis -- --locked
if ($LASTEXITCODE -ne 0) { throw "tauri nsis bundle failed" }

$exePath = "target/release/abacus-desktop.exe"
if (-not (Test-Path $exePath)) {
    $exePath = "target/release/Abacus.exe"
}
if (-not (Test-Path $exePath)) {
    throw "Release executable not found under target/release/"
}

$exeBytes = (Get-Item $exePath).Length
$exeLimit = 12 * 1024 * 1024
Write-Host "Executable: $exePath ($exeBytes bytes, limit: $exeLimit bytes)"
if ($exeBytes -gt $exeLimit) {
    throw "Executable exceeds 12 MB hard limit ($exeBytes > $exeLimit)"
}

$nsisFile = Get-ChildItem -Path "target/release/bundle/nsis" -Filter "*.exe" | Select-Object -First 1
if (-not $nsisFile) {
    throw "NSIS installer not found in target/release/bundle/nsis"
}
$nsisLimit = 8 * 1024 * 1024
Write-Host "NSIS installer: $($nsisFile.FullName) ($($nsisFile.Length) bytes, limit: $nsisLimit bytes)"
if ($nsisFile.Length -gt $nsisLimit) {
    throw "NSIS installer exceeds 8 MB hard limit ($($nsisFile.Length) > $nsisLimit)"
}

Write-Host "=== 4. Portable ZIP Package ==="
$outDir = "target/release/dist-windows"
if (Test-Path $outDir) { Remove-Item -Recurse -Force $outDir }
$portableStage = Join-Path $outDir "Abacus-Portable-x64"
New-Item -ItemType Directory -Force -Path $portableStage | Out-Null

Copy-Item $exePath (Join-Path $portableStage "Abacus.exe")
Copy-Item "README.md" (Join-Path $portableStage "README.md")
$portableUncompressed = (Get-ChildItem -Path $portableStage -Recurse -File | Measure-Object -Property Length -Sum).Sum
$installLimit = 18 * 1024 * 1024
Write-Host "Portable unpacked size: $portableUncompressed bytes (limit: $installLimit bytes)"
if ($portableUncompressed -gt $installLimit) {
    throw "Portable unpacked size exceeds 18 MB hard limit ($portableUncompressed > $installLimit)"
}

$zipPath = Join-Path $outDir "Abacus-Portable-x64.zip"
Compress-Archive -Path "$portableStage/*" -DestinationPath $zipPath -Force
Copy-Item $nsisFile.FullName (Join-Path $outDir "Abacus-Setup-x64.exe")

Write-Host "=== 5. SHA-256 Checksums ==="
Get-FileHash -Algorithm SHA256 (Join-Path $outDir "Abacus-Setup-x64.exe"), $zipPath, $exePath |
    Format-Table -AutoSize |
    Out-String |
    Tee-Object -FilePath (Join-Path $outDir "checksums.txt")

Write-Host "Windows build and size gates PASSED."
