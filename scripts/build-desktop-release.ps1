#Requires -Version 7.2
[CmdletBinding()]
param(
    [switch]$SkipDependencyInstall,
    [switch]$AppOnly,
    [ValidateSet("2D")][string]$AvatarProfile = "2D",
    [string]$ArtifactDirectory = "artifacts",
    [switch]$RequireCleanWorktree,
    [string]$ReleaseTag,
    [string]$SigningCertificateThumbprint,
    [string]$TimestampUrl = "http://timestamp.digicert.com"
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$python = Join-Path $root '.venv/Scripts/python.exe'
function Invoke-VerifiedStep {
    param([string]$Tool, [Parameter(ValueFromRemainingArguments)] [string[]]$Arguments)
    & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Tool failed ($LASTEXITCODE)" }
}
function Set-IrisSignature([string]$File) {
    if (!$SigningCertificateThumbprint) { return }
    $cert = Get-Item "Cert:\CurrentUser\My\$SigningCertificateThumbprint"
    $result = Set-AuthenticodeSignature -FilePath $File -Certificate $cert -TimestampServer $TimestampUrl -HashAlgorithm SHA256
    if ($result.Status -ne 'Valid' -or !(Get-AuthenticodeSignature $File).TimeStamperCertificate) { throw "Invalid signature on $File" }
}
Push-Location $root
try {
    if ($RequireCleanWorktree -or $ReleaseTag) {
        $changes = git status --porcelain --untracked-files=all
        if ($LASTEXITCODE -or $changes) { throw 'Clean worktree required' }
    }
    if ($ReleaseTag) { Invoke-VerifiedStep $python scripts/sync_version.py --release-tag $ReleaseTag }
    Invoke-VerifiedStep $python scripts/check_docs.py
    Invoke-VerifiedStep $python scripts/avatar_assets.py check-public
    $version = (Get-Content VERSION -Raw).Trim()
    $output = [IO.Path]::GetFullPath($ArtifactDirectory, $root)
    $app = Join-Path $output "Iris-$version-app"
    $installer = Join-Path $output "Iris_$($version)_x64-setup.exe"
    if ((Test-Path $app) -or (Test-Path $installer)) { throw "Choose a fresh artifact directory: $output" }
    $work = Join-Path $root "build/native-$([guid]::NewGuid().ToString('N'))"
    $source = Join-Path $work 'source.json'
    Invoke-VerifiedStep $python scripts/check_preinstaller_app.py --record-source --output $source
    if (!$SkipDependencyInstall) {
        foreach ($project in 'apps/web','apps/desktop') { Invoke-VerifiedStep npm ci --prefix $project --no-audit --no-fund }
    }
    Invoke-VerifiedStep npm --prefix apps/web run build
    foreach ($crate in 'iris-core','iris-model','iris-tiny') {
        Invoke-VerifiedStep cargo build --release --locked --manifest-path "apps/$crate/Cargo.toml"
    }
    $tauri = Join-Path $root 'apps/desktop/src-tauri'
    Invoke-VerifiedStep cargo build --release --locked --manifest-path "$tauri/Cargo.toml" --features tauri/custom-protocol
    Invoke-VerifiedStep $python scripts/stage_native_runtime.py $app
    $release = Join-Path $tauri 'target/release'
    Copy-Item "$release/neuroasist-desktop.exe" "$app/Iris.exe"
    Copy-Item apps/iris-tiny/target/release/IrisTiny.exe $app
    foreach ($crate in 'iris-core','iris-model') { Copy-Item "apps/$crate/target/release/$crate.exe" "$app/core" }
    foreach ($file in Get-ChildItem $app -File -Recurse -Filter *.exe) { Set-IrisSignature $file.FullName }
    if ((& "$app/core/iris-core.exe" --version) -ne "iris-core $version") { throw "Wrong bundled core version" }
    Invoke-VerifiedStep $python scripts/check_native_worker.py $app
    Invoke-VerifiedStep $python scripts/check_preinstaller_app.py --app $app --source-record $source --output "$output/application.json"
    if (!$AppOnly) {
        $theme = Join-Path $work 'theme'
        & "$tauri/nsis/build-theme.ps1" -OutputDirectory $theme
        $resources = @{}
        foreach ($file in Get-ChildItem -LiteralPath $app -File -Recurse) {
            $relative = [IO.Path]::GetRelativePath($app, $file.FullName).Replace('\','/')
            if ($relative -ne 'Iris.exe') { $resources[$file.FullName.Replace('\','/')] = $relative }
        }
        Copy-Item "$app/Iris.exe" "$release/Iris.exe" -Force
        $config = @{mainBinaryName='Iris';bundle=@{resources=$resources;windows=@{nsis=@{
            template="$tauri/nsis/installer.nsi";installerHooks="$theme/iris-theme-inputs.nsh"
            installerIcon="$tauri/icons/icon.ico";uninstallerIcon="$tauri/icons/icon.ico";languages=@('English','Russian')
        }}}}
        $override = Join-Path $work 'native.json'
        $config | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 $override
        $start = [datetime]::UtcNow
        Push-Location apps/desktop
        try { Invoke-VerifiedStep ./node_modules/.bin/tauri.cmd bundle --bundles nsis --config $override --features tauri/custom-protocol }
        finally { Pop-Location }
        $nsis = Get-Item "$release/bundle/nsis/Iris_$($version)_x64-setup.exe"
        if ($nsis.LastWriteTimeUtc -lt $start) { throw "Stale NSIS output" }
        Copy-Item $nsis.FullName $installer
        Set-IrisSignature $installer
        $signature = if ($SigningCertificateThumbprint) {'authenticode'} else {'unsigned'}
        Invoke-VerifiedStep $python scripts/check_release_artifact.py --artifact $installer --staging $app --version $version --avatar-profile 2D --signing-status $signature --source-record $source --output "$output/iris-$version-release-manifest.json"
    }
    Copy-Item Docs/rc-windows.md "$output/INSTALL.md"
    Get-ChildItem $output -Recurse -File -Exclude SHA256SUMS.txt | Sort-Object FullName | ForEach-Object {
        "$((Get-FileHash -LiteralPath $_.FullName).Hash.ToLowerInvariant())  $([IO.Path]::GetRelativePath($output,$_.FullName).Replace('\','/'))"
    } | Set-Content "$output/SHA256SUMS.txt" -Encoding ascii
} finally { Pop-Location }
