param([switch]$SkipBuild, [string]$InnoCompiler, [int]$Jobs = 2)
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    if (-not $SkipBuild) {
        cargo fmt --check
        if ($LASTEXITCODE) { throw 'Formatting check failed' }
        cargo test --locked --offline -j $Jobs -- --test-threads=1
        if ($LASTEXITCODE) { throw 'Tests failed' }
        node --test tests\ui-state.test.cjs
        if ($LASTEXITCODE) { throw 'Interface state checks failed' }
        cargo build --release --locked --offline -j $Jobs
        if ($LASTEXITCODE) { throw 'Build failed' }
    }
    & ./tools/dependency-notices.ps1
    $package = Join-Path $PSScriptRoot 'dist\portable'
    New-Item -ItemType Directory -Force (Join-Path $package 'engine') | Out-Null
    Copy-Item target\release\AxentraZip.exe -Destination $package
    Copy-Item vendor\7zip\* -Destination (Join-Path $package 'engine')
    Copy-Item README.txt,THIRD-PARTY-NOTICES.txt,axentra.app.json -Destination $package
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "([^"]+)"').Matches[0].Groups[1].Value
    Compress-Archive -Path "$package\*" -DestinationPath "dist\AxentraZip-$version-portable.zip" -Force
    $compiler = if ($InnoCompiler) { $InnoCompiler } else { Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe' }
    if (-not (Test-Path $compiler)) { $compiler = Join-Path $env:USERPROFILE 'AppData\Local\Programs\Inno Setup 6\ISCC.exe' }
    if (-not (Test-Path $compiler)) { $compiler = Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe' }
    if (-not (Test-Path $compiler)) { throw 'Inno Setup 6 is needed to compile the installer. Portable package is ready.' }
    & $compiler "/DAppVersion=$version" installer\AxentraZip.iss
    if ($LASTEXITCODE) { throw 'Installer compilation failed' }
    Get-FileHash "dist\AxentraZip-$version-Setup.exe","dist\AxentraZip-$version-portable.zip" -Algorithm SHA256
} finally { Pop-Location }
