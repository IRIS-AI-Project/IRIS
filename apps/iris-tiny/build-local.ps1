[CmdletBinding()]
param(
    [string] $IrisExe
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$target = $null
if ($IrisExe) {
    $target = (Get-Item -LiteralPath $IrisExe)
    if ($target.PSIsContainer -or $target.Name -ine 'Iris.exe') {
        throw 'IrisExe must point to a local Iris.exe.'
    }
}

$manifest = Join-Path $PSScriptRoot 'Cargo.toml'
$output = Join-Path $repo 'artifacts/iris-tiny-preview'
$targetDir = Join-Path $env:TEMP 'iris-tiny-target'
cargo build --manifest-path $manifest --target-dir $targetDir --release --locked
if ($LASTEXITCODE -ne 0) {
    throw 'Iris Tiny build failed.'
}

New-Item -ItemType Directory -Force -Path $output | Out-Null
Copy-Item -LiteralPath (Join-Path $repo 'apps/desktop/src-tauri/icons/icon.ico') -Destination (Join-Path $output 'IrisTiny.ico') -Force
Copy-Item -LiteralPath (Join-Path $repo 'apps/web/src/fonts/Geologica-Variable.ttf') -Destination $output -Force
Copy-Item -LiteralPath (Join-Path $repo 'third-party/font-notices/Geologica-OFL.txt') -Destination $output -Force
$localConfig = if ($target) { @{iris = $target.FullName} } else { @{} }
$localConfig | ConvertTo-Json -Compress | Set-Content -LiteralPath (Join-Path $output 'iris-tiny.local.json') -Encoding utf8NoBOM
$executable = Join-Path $output 'IrisTiny.exe'
Copy-Item -LiteralPath (Join-Path $targetDir 'release/IrisTiny.exe') -Destination $executable -Force
Write-Output $executable
