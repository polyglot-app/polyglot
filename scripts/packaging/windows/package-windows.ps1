param(
    [string]$Version = "0.1.0",
    [string]$OutDir = "dist\windows"
)

$ErrorActionPreference = "Stop"

$RootDir = Resolve-Path (Join-Path $PSScriptRoot "..\..\..")
Set-Location $RootDir

Write-Host "==> Compiling i18n catalogs (GUI & CLI)"
cargo run --locked -p polyglot-cli -- build --config crates/polyglot-gui/polyglot.toml
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo run --locked -p polyglot-cli -- build --config crates/polyglot-cli/polyglot.toml
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "==> Building Windows release executables (.exe)"
cargo build --locked --release -p polyglot-gui -p polyglot-cli
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$Dest = Join-Path $RootDir $OutDir
New-Item -ItemType Directory -Force -Path $Dest | Out-Null

$GuiExe = Join-Path $RootDir "target\release\polyglot-gui.exe"
$CliExe = Join-Path $RootDir "target\release\polyglot.exe"

$TargetTriple = "x86_64-pc-windows-msvc"
$GuiReleaseExe = Join-Path $Dest "polyglot-gui-$Version-$TargetTriple-ce.exe"
$CliReleaseExe = Join-Path $Dest "polyglot-cli-$Version-$TargetTriple-ce.exe"

Copy-Item -Force $GuiExe $GuiReleaseExe
Copy-Item -Force $CliExe $CliReleaseExe

$StageDir = Join-Path $Dest "zip-staging"
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null
Copy-Item -Force $GuiExe (Join-Path $StageDir "polyglot-gui.exe")
Copy-Item -Force $CliExe (Join-Path $StageDir "polyglot.exe")

$ZipPath = Join-Path $Dest "polyglot-$Version-$TargetTriple-ce.zip"
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path (Join-Path $StageDir "polyglot-gui.exe"), (Join-Path $StageDir "polyglot.exe") -DestinationPath $ZipPath

$CliZipPath = Join-Path $Dest "polyglot-cli-$Version-$TargetTriple-ce.zip"
if (Test-Path $CliZipPath) { Remove-Item -Force $CliZipPath }
Compress-Archive -Path (Join-Path $StageDir "polyglot.exe") -DestinationPath $CliZipPath
Remove-Item -Recurse -Force $StageDir

Write-Host "==> Windows release artifacts ready in $Dest"
Get-ChildItem $Dest
