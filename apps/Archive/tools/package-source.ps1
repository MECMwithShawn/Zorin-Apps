$ErrorActionPreference = 'Stop'
$sourceRoot = Split-Path $PSScriptRoot
Push-Location $sourceRoot
try {
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "([^"]+)"').Matches[0].Groups[1].Value
    $files = @(rg --files --hidden --glob '!target/**' --glob '!dist/**' --glob '!tools/icon-renderer/target/**' --glob '!tests/scratch/**' --glob '!.git/**')
    if ($LASTEXITCODE) { throw 'Source file enumeration failed' }
    $destination = Join-Path $sourceRoot "dist\AxentraZip-$version-source.zip"
    # Replace only this generated archive; no source or working directory is removed.
    $stream = [System.IO.File]::Open($destination,[System.IO.FileMode]::Create)
    $archive = [System.IO.Compression.ZipArchive]::new($stream,[System.IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($relative in ($files | Sort-Object)) {
            $entry = 'axentra-zip/' + $relative.Replace('\','/')
            [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive,(Join-Path $sourceRoot $relative),$entry,[System.IO.Compression.CompressionLevel]::Optimal)
        }
    } finally { $archive.Dispose(); $stream.Dispose() }
    Get-FileHash -LiteralPath $destination -Algorithm SHA256
} finally { Pop-Location }
