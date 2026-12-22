# Build the MSI from the PyInstaller folder (run packaging\windows\build.ps1 -NoInstaller first, or the full
# build.ps1). Needs the WiX Toolset v5 or later: `wix` on PATH (winget install WiXToolset.WiXCLI, or
# dotnet tool install --global wix). Output: dist\AxentraPDF-<version>.msi
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..")
if (-not (Test-Path .\dist\axentra\axentra.exe)) { throw "dist\axentra not found: run packaging\windows\build.ps1 first" }
if (-not (Get-Command wix -ErrorAction SilentlyContinue)) { throw "WiX Toolset (wix) not found on PATH" }
$version = (.\.venv\Scripts\python -c "import tomllib;print(tomllib.load(open('pyproject.toml','rb'))['project']['version'])")
$out = "dist\AxentraPDF-$version.msi"
wix build packaging\windows\axentra.wxs -arch x64 -o $out `
    -d "Version=$version" -d "DistDir=$((Resolve-Path .\dist\axentra).Path)" `
    -d "IconFile=$((Resolve-Path .\packaging\icons\axentra.ico).Path)" `
    -d "AssocFile=$((Resolve-Path .\packaging\windows\default-associations.xml).Path)" `
    -d "IconsDir=$((Resolve-Path .\packaging\icons).Path)"
if ($LASTEXITCODE -ne 0) { throw "wix build failed (exit $LASTEXITCODE)" }
Write-Host "Built $out"
