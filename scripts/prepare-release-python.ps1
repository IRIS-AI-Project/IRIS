[CmdletBinding()]
param(
    [string]$PyAVWheelPath,
    [switch]$SkipDependencyInstall
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$buildRoot = Join-Path $root "build"
$releaseEnvironment = Join-Path $buildRoot "release-venv"
$python = Join-Path $releaseEnvironment "Scripts\python.exe"
$lock = Get-Content -Raw -LiteralPath (Join-Path $root "third-party\ffmpeg\windows-x64-wheel.json") | ConvertFrom-Json

if (-not $PyAVWheelPath) {
    $PyAVWheelPath = Join-Path $buildRoot "release-wheels\$($lock.filename)"
}
if (-not (Test-Path -LiteralPath $PyAVWheelPath -PathType Leaf)) {
    throw "The pinned PyAV wheel is required at $PyAVWheelPath. See third-party/ffmpeg/README.md."
}
$wheel = (Get-Item -LiteralPath $PyAVWheelPath).FullName
if ([IO.Path]::GetFileName($wheel) -cne $lock.filename) {
    throw "Expected PyAV wheel $($lock.filename), found $wheel."
}
if ((Get-FileHash -LiteralPath $wheel -Algorithm SHA256).Hash -ne $lock.sha256) {
    throw "PyAV wheel SHA-256 does not match the release lock: $wheel"
}

function Assert-LastExitCode([string]$Step) {
    if ($LASTEXITCODE -ne 0) {
        throw "$Step failed with exit code $LASTEXITCODE"
    }
}

if (-not $SkipDependencyInstall) {
    $bootstrapPython = Join-Path $root ".venv\Scripts\python.exe"
    if (-not (Test-Path -LiteralPath $bootstrapPython -PathType Leaf)) {
        throw "Bootstrap Python virtual environment not found at $bootstrapPython"
    }

    # Keep PyInstaller away from optional packages in the developer environment.
    if (Test-Path -LiteralPath $releaseEnvironment) {
        $existing = Get-Item -LiteralPath $releaseEnvironment
        $resolvedEnvironment = (Resolve-Path -LiteralPath $releaseEnvironment).Path
        $resolvedBuildRoot = (Resolve-Path -LiteralPath $buildRoot).Path
        if (-not $existing.PSIsContainer -or
                $resolvedEnvironment -ne (Join-Path $resolvedBuildRoot "release-venv") -or
                ($existing.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
                ((Get-Item -LiteralPath $buildRoot).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Refusing to replace release environment at $resolvedEnvironment"
        }
        Remove-Item -LiteralPath $resolvedEnvironment -Recurse -Force
    }
    New-Item -ItemType Directory -Force -Path $buildRoot | Out-Null
    & $bootstrapPython -m venv $releaseEnvironment
    Assert-LastExitCode "Creating isolated release Python environment"
    & $python -m pip install --requirement (Join-Path $root "requirements\torch-cpu.txt")
    Assert-LastExitCode "Installing CPU PyTorch runtime"

    # pip resolves av==18.0.0 and every transitive av requirement against this
    # direct archive requirement in the same transaction.
    $wheelUri = [uri]::new($wheel).AbsoluteUri
    & $python -m pip install --requirement (Join-Path $root "requirements\build.txt") `
        "av @ $wheelUri#sha256=$($lock.sha256)"
    Assert-LastExitCode "Installing release Python dependencies"
    & $python (Join-Path $root "scripts\check_python_dependencies.py") --profile runtime --profile build --strict
    Assert-LastExitCode "Validating isolated release Python dependencies"
}
elseif (-not (Test-Path -LiteralPath $python -PathType Leaf)) {
    throw "-SkipDependencyInstall requires the isolated release environment at $releaseEnvironment"
}

& $python (Join-Path $root "scripts\check_release_pyav.py") --wheel $wheel --sha256 $lock.sha256
Assert-LastExitCode "Verifying the installed PyAV wheel and native files"
