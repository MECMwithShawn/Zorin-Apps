param([string]$InnoCompiler)
$ErrorActionPreference = 'Stop'
$sourceRoot = Split-Path $PSScriptRoot
$testId = [guid]::NewGuid().ToString('N')
$testRoot = Join-Path $sourceRoot "tests\scratch\installer-$testId"
$installRoot = Join-Path $testRoot 'Installed'
$registryPath = "Software\AxentraZipInstallerTest\$testId"
New-Item -ItemType Directory -Force $testRoot | Out-Null
$resolvedRoot = (Resolve-Path -LiteralPath $testRoot).Path
$expectedBase = (Resolve-Path -LiteralPath (Join-Path $sourceRoot 'tests\scratch')).Path + '\'
if (-not $resolvedRoot.StartsWith($expectedBase, [System.StringComparison]::OrdinalIgnoreCase)) { throw 'Test root is outside the workspace test directory' }
if (-not $InnoCompiler) { $InnoCompiler = Join-Path $env:USERPROFILE 'AppData\Local\Programs\Inno Setup 6\ISCC.exe' }
& $InnoCompiler /Qp "/DTestRoot=$testRoot" "/DTestRegistry=$registryPath" (Join-Path $PSScriptRoot 'AxentraZip.iss')
if ($LASTEXITCODE) { throw 'Test installer compilation failed' }

function Invoke-Silent([string]$Executable,[string[]]$Arguments) {
    $process = Start-Process -FilePath $Executable -ArgumentList $Arguments -WindowStyle Hidden -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "Silent process failed with exit code $($process.ExitCode): $Executable" }
}
function Assert-Payload {
    $payload = Join-Path $sourceRoot 'dist\portable'
    foreach ($file in Get-ChildItem -LiteralPath $payload -File -Recurse) {
        $relative = [System.IO.Path]::GetRelativePath($payload,$file.FullName)
        $installed = Join-Path $installRoot $relative
        if (-not (Test-Path -LiteralPath $installed -PathType Leaf)) { throw "Missing installed file: $relative" }
        if ((Get-FileHash -LiteralPath $file.FullName).Hash -ne (Get-FileHash -LiteralPath $installed).Hash) { throw "Installed payload differs: $relative" }
    }
}
$setup = Join-Path $testRoot 'AxentraZip-test-Setup.exe'
$common = @('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/SP-','/TASKS=desktopicon,explorer')
Invoke-Silent $setup ($common + ('/LOG="' + (Join-Path $testRoot 'install.log') + '"'))
Assert-Payload
foreach ($shortcut in @('Programs','Desktop')) {
    if (-not (Test-Path -LiteralPath (Join-Path $testRoot "Shortcuts\$shortcut\Axentra Zip.lnk"))) { throw "Missing $shortcut test shortcut" }
}
$key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("$registryPath\SystemFileAssociations\.zip\shell\AxentraZip\command")
if ($null -eq $key) { throw 'Test Explorer registration is missing' }
try { if ($key.GetValue('') -ne ('"' + (Join-Path $installRoot 'AxentraZip.exe') + '" "%1"')) { throw 'Explorer command quoting is incorrect' } } finally { $key.Dispose() }

# Only the file-based self-test branch runs; the normal window is never started.
$roundTrip = Join-Path $testRoot 'installed-engine-test'
Invoke-Silent (Join-Path $installRoot 'AxentraZip.exe') @('--self-test',('"' + $roundTrip + '"'))
$engineResult = Get-Content -LiteralPath ($roundTrip + '.json') -Raw | ConvertFrom-Json
if (-not $engineResult.ok) { throw "Installed engine checks failed: $($engineResult.detail)" }

# A second unattended install exercises replacement of the same owned payload.
Invoke-Silent $setup ($common + ('/LOG="' + (Join-Path $testRoot 'upgrade.log') + '"'))
Assert-Payload
Invoke-Silent (Join-Path $installRoot 'unins000.exe') @('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART',('/LOG="' + (Join-Path $testRoot 'uninstall.log') + '"'))
if (Test-Path -LiteralPath (Join-Path $installRoot 'AxentraZip.exe')) { throw 'Uninstall left the application executable' }
foreach ($shortcut in @('Programs','Desktop')) {
    if (Test-Path -LiteralPath (Join-Path $testRoot "Shortcuts\$shortcut\Axentra Zip.lnk")) { throw "Uninstall left the $shortcut shortcut" }
}
$key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($registryPath)
if ($null -ne $key) { $key.Dispose(); throw 'Uninstall left the test registry namespace' }
$report = [ordered]@{ passed=$true; tests=@('silent per-user install','payload SHA-256 parity','isolated shortcuts','quoted Explorer command','installed engine round trips','silent upgrade','silent uninstall','registry and shortcut cleanup'); testRoot=$testRoot; desktopOpened=$false }
$report | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $sourceRoot 'dist\installer-test-results.json') -Encoding utf8
$report | ConvertTo-Json -Depth 5
