param(
    [string]$Version = "0.1.0",
    [string]$OutDir = "dist\windows"
)

$ErrorActionPreference = "Stop"

$RootDir = Resolve-Path (Join-Path $PSScriptRoot "..\..")
Set-Location $RootDir

Write-Host "==> Building Windows release executables (.exe)"
cargo build --locked --release -p polyglot-gui -p polyglot-cli

$Dest = Join-Path $RootDir $OutDir
New-Item -ItemType Directory -Force -Path $Dest | Out-Null

$GuiExe = Join-Path $RootDir "target\release\polyglot-gui.exe"
$CliExe = Join-Path $RootDir "target\release\polyglot.exe"

Copy-Item -Force $GuiExe (Join-Path $Dest "Polyglot.exe")
Copy-Item -Force $CliExe (Join-Path $Dest "polyglot.exe")

$ZipPath = Join-Path $Dest "Polyglot-$Version-x86_64-pc-windows-msvc.zip"
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path (Join-Path $Dest "Polyglot.exe"), (Join-Path $Dest "polyglot.exe") -DestinationPath $ZipPath

Write-Host "==> Windows release artifacts ready in $Dest"
Get-ChildItem $Dest
