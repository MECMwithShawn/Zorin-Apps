$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot)
try {
    $metadata = cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Could not read Cargo metadata' }
    $notice = [System.Text.StringBuilder]::new()
    [void]$notice.AppendLine('Rust dependency notices for Axentra Zip 0.1.3')
    $resolved = @($metadata.resolve.nodes | ForEach-Object { $_.id })
    foreach ($package in ($metadata.packages | Where-Object { $_.id -in $resolved } | Sort-Object name,version)) {
        if ($package.name -eq 'axentra-zip') { continue }
        [void]$notice.AppendLine("`n============================================================")
        [void]$notice.AppendLine("$($package.name) $($package.version)")
        [void]$notice.AppendLine("License expression: $($package.license)")
        [void]$notice.AppendLine("Source: $($package.repository)")
        $root = Split-Path $package.manifest_path
        $files = @(Get-ChildItem -LiteralPath $root -File | Where-Object { $_.Name -match '^(LICENSE|LICENCE|COPYING|COPYRIGHT|NOTICE)' })
        if ($package.license_file) { $files += Get-Item -LiteralPath (Join-Path $root $package.license_file) }
        if ($package.name -like 'webview2-com*') { $files += Get-Item -LiteralPath (Join-Path $PSScriptRoot 'licenses\webview2-rs-LICENSE') }
        # Some packages keep the individual texts in LICENSES/ instead of at root.
        foreach ($folder in @('LICENSES','licenses')) {
            $nested = Join-Path $root $folder
            if (Test-Path -LiteralPath $nested -PathType Container) { $files += Get-ChildItem -LiteralPath $nested -File -Recurse }
        }
        foreach ($file in ($files | Sort-Object FullName -Unique)) {
            [void]$notice.AppendLine("`n--- $($file.Name) ---")
            [void]$notice.AppendLine((Get-Content -LiteralPath $file.FullName -Raw))
        }
        if (-not $files.Count) { throw "No license text found for $($package.name) $($package.version)" }
    }
    [System.IO.File]::WriteAllText((Join-Path $PWD 'vendor\7zip\rust-dependency-notices.txt'),$notice.ToString(),[System.Text.UTF8Encoding]::new($false))
} finally { Pop-Location }
