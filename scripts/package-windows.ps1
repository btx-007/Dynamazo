# Builds the per-user Windows installer dist\Dynamazo-<version>-x64.msi (phase 10).
# Needs the WiX Toolset 3 (candle.exe, light.exe): pass its bin folder with -WixBin, or set the WIX
# environment variable to the WiX folder (GitHub's Windows runners do). See packaging/windows/dynamazo.wxs.
param([string]$WixBin = "")
$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
Set-Location $root

if (-not $WixBin) {
    if ($env:WIX) { $WixBin = Join-Path $env:WIX "bin" } else { throw "WiX 3 not found: pass -WixBin or set WIX" }
}
$candle = Join-Path $WixBin "candle.exe"
$light = Join-Path $WixBin "light.exe"

# Version from [workspace.package] in Cargo.toml.
$version = (Select-String -Path Cargo.toml -Pattern '^version = "([0-9.]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value

# "Continue" around cargo: it writes progress to stderr. Failures are caught by the exit codes.
$ErrorActionPreference = "Continue"
cargo build --release -p dynamazo-app -p dynamazo-launch -p dynamazo-cli
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo build --release -p dynamazo-filter --target wasm32-unknown-unknown
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$ErrorActionPreference = "Stop"
if (-not (Test-Path docs\user-guide.html)) { throw "docs\user-guide.html is missing" }

$obj = Join-Path $root "target\wix"
New-Item -ItemType Directory -Force $obj, dist | Out-Null
$wasm = Join-Path $root "target\wasm32-unknown-unknown\release\dynamazo_filter.wasm"
& $candle -nologo -arch x64 -ext WixUIExtension `
    "-dVersion=$version" "-dRepoDir=$root" "-dBinDir=$root\target\release" "-dWasm=$wasm" `
    -out "$obj\" packaging\windows\dynamazo.wxs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$msi = Join-Path $root "dist\Dynamazo-$version-x64.msi"
& $light -nologo -ext WixUIExtension -cultures:en-us -out $msi "$obj\dynamazo.wixobj"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Write-Output "built $msi"