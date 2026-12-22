# Build Axentra for Windows: PyInstaller folder in dist\axentra, then (if Inno Setup is installed) the installer.
# Requires Python 3.12; the installer step needs Inno Setup 6 (iscc on PATH). Use -NoInstaller to stop after
# the PyInstaller build. Unsigned builds won't start on PCs with Smart App Control on; sign them for release.
param([switch]$NoInstaller)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..")

function Check($what) { if ($LASTEXITCODE -ne 0) { throw "$what failed (exit $LASTEXITCODE)" } }

if (-not (Test-Path .\.venv\Scripts\python.exe)) { python -m venv .venv; Check "Creating the virtual environment" }
.\.venv\Scripts\python -m pip install -e ".[build]"; Check "Installing build dependencies"

# Build with a minimal PATH: other programs' folders (JDKs, image libraries...) carry their own copies of the
# Windows C runtime, which PyInstaller would otherwise bundle. axentra.spec also refuses foreign DLLs.
$savedPath = $env:PATH
$python = Split-Path (.\.venv\Scripts\python -c "import sys; print(sys.base_prefix + '\\python.exe')")
$env:PATH = @("$env:SystemRoot\System32", $env:SystemRoot, (Resolve-Path .\.venv\Scripts).Path, $python) -join ";"
try {
    .\.venv\Scripts\python -m PyInstaller packaging\axentra.spec --clean --noconfirm; Check "PyInstaller"
} finally { $env:PATH = $savedPath }
Copy-Item LICENSE dist\axentra\LICENSE.txt   # the AGPL travels with the program (and so into both installers)

# The app is a windowed program: wait for it and read its exit code, or a broken build looks fine. Bound the
# wait: if the app can't start, PyInstaller shows a modal error dialog that nobody may be there to close.
$test = Start-Process -FilePath .\dist\axentra\axentra.exe -ArgumentList "--self-test" -PassThru -WindowStyle Hidden
$null = $test.Handle  # keep the handle so ExitCode is available after the wait
if (-not $test.WaitForExit(300000)) {
    $test.Kill()
    throw "Packaged app self-test didn't finish in 5 minutes (a startup error dialog may be open)"
}
$test.WaitForExit()
if ($test.ExitCode -ne 0) { throw "Packaged app self-test failed (exit $($test.ExitCode))" }
Write-Host "Packaged app self-test passed"

if ($NoInstaller) { return }
if (-not (Get-Command iscc -ErrorAction SilentlyContinue)) { throw "Inno Setup (iscc) not found; install it or pass -NoInstaller" }
$env:AXENTRA_VERSION = (.\.venv\Scripts\python -c "import tomllib;print(tomllib.load(open('pyproject.toml','rb'))['project']['version'])")
iscc packaging\windows\axentra.iss; Check "Inno Setup"
