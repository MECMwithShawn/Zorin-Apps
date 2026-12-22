# Build Axentra Command: tests, the release exe, then the per-user installer (Inno Setup 6).
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    cargo test --release --quiet
    if ($LASTEXITCODE) { throw 'tests failed' }
    cargo build --release
    if ($LASTEXITCODE) { throw 'build failed' }
    $version = (Select-String -Path "$PSScriptRoot\Cargo.toml" -Pattern '^version = "([^"]+)"').Matches[0].Groups[1].Value
    # Signed when signing is set up on this PC (docs/CODE-SIGNING.md); otherwise a note.
    & "$PSScriptRoot\scripts\sign.ps1" "$PSScriptRoot\target\release\AxentraCommand.exe"
    $iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
    if ($iscc) {
        & $iscc /Q "/DAppVersion=$version" "$PSScriptRoot\installer\AxentraCommand.iss"; if ($LASTEXITCODE) { throw 'installer failed' }
        & "$PSScriptRoot\scripts\sign.ps1" "$PSScriptRoot\dist\AxentraCommand-$version-Setup.exe"
    }
    else { Write-Warning 'Inno Setup 6 not found; skipped the installer.' }
    Get-ChildItem "$PSScriptRoot\dist" -Filter *.exe | ForEach-Object {
        '{0}  {1,8:N1} MB  {2}' -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), ($_.Length / 1MB), $_.Name
    }
} finally { Pop-Location }
