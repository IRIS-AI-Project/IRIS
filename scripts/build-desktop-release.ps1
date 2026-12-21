[CmdletBinding()]
param(
    [switch]$SkipDependencyInstall,
    [switch]$ReuseCore,
    [switch]$AppOnly,
    [ValidateSet("2D", "3D")]
    [string]$AvatarProfile = "2D",
    [string]$AvatarPackage,
    [string]$AvatarPackageSha256,
    [string]$ArtifactDirectory = "artifacts",
    [switch]$RequireCleanWorktree,
    [ValidateNotNullOrEmpty()]
    [string]$ReleaseTag,
    [string]$SigningCertificateThumbprint,
    [string]$TimestampUrl = "http://timestamp.digicert.com",
    [string]$PyAVWheelPath
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$bootstrapPython = Join-Path $root ".venv\Scripts\python.exe"
$releaseEnvironment = Join-Path $root "build\release-venv"
$python = Join-Path $releaseEnvironment "Scripts\python.exe"
$desktop = Join-Path $root "apps\desktop"
$tauri = Join-Path $desktop "src-tauri"
$cargoTargetRoot = if ($env:CARGO_TARGET_DIR) {
    [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR)
} else {
    Join-Path $tauri "target"
}
$tauriReleaseOutput = Join-Path $cargoTargetRoot "release"
$releaseBuildRoot = if ($env:NEUROASIST_RELEASE_BUILD_DIR) {
    [IO.Path]::GetFullPath($env:NEUROASIST_RELEASE_BUILD_DIR)
} else {
    Join-Path $root "build"
}
$output = Join-Path $releaseBuildRoot "core"
$avatarResource = $null
$avatarReceipt = $null
$includeUnityAvatar = $AvatarProfile -eq "3D"
$version = (Get-Content -Raw -LiteralPath (Join-Path $root "VERSION")).Trim()
$artifactRoot = if ([IO.Path]::IsPathFullyQualified($ArtifactDirectory)) {
    $ArtifactDirectory
} else {
    Join-Path $root $ArtifactDirectory
}

$artifactStem = "iris-$version"
if ($includeUnityAvatar) {
    $artifactRoot = Join-Path $artifactRoot "private-3d"
    $artifactStem = "iris-$version-private-3d"
}

function Assert-LastExitCode([string]$Step) {
    if ($LASTEXITCODE -ne 0) {
        throw "$Step failed with exit code $LASTEXITCODE"
    }
}

# The public Iris profile ships a CPU base sidecar. The development PyTorch wheel can carry
# several GiB of optional CUDA DLLs even though the shipped default is
# VOICE_STT_DEVICE=cpu.  NSIS cannot package an input above 2 GiB, and the CPU
# runtime must not advertise GPU support it does not contain.
$cudaLibraryPrefixes = @(
    "c10_cuda", "caffe2_nvrtc", "cublas", "cuda", "cudart", "cudnn",
    "cufft", "curand", "cusolver", "cusparse", "cupti", "nvjitlink",
    "nvperf", "nvrtc", "nvtoolsext", "torch_cuda"
)

function Remove-CudaLibraries([string]$SidecarRoot) {
    $resolvedSidecar = (Resolve-Path -LiteralPath $SidecarRoot -ErrorAction Stop).Path
    $cudaLibraries = @(
        Get-ChildItem -LiteralPath $resolvedSidecar -Recurse -File -Filter "*.dll" |
        Where-Object {
            $libraryName = $_.Name.ToLowerInvariant()
            $cudaLibraryPrefixes | Where-Object { $libraryName.StartsWith($_) } | Select-Object -First 1
        }
    )

    foreach ($library in $cudaLibraries) {
        Remove-Item -LiteralPath $library.FullName -Force
    }
    if ($cudaLibraries.Count -gt 0) {
        Write-Host "Removed $($cudaLibraries.Count) CUDA-only DLL(s) from the CPU release sidecar."
    }

    $remaining = Get-ChildItem -LiteralPath $resolvedSidecar -Recurse -File -Filter "*.dll" |
        Where-Object {
            $libraryName = $_.Name.ToLowerInvariant()
            $cudaLibraryPrefixes | Where-Object { $libraryName.StartsWith($_) } | Select-Object -First 1
        }
    if ($null -ne $remaining) {
        throw "CPU release sidecar still contains CUDA-only DLL(s): $($remaining.FullName -join '; ')"
    }
}

if ($RequireCleanWorktree -or $ReleaseTag) {
    $changes = @(git -C $root status --porcelain --untracked-files=all)
    Assert-LastExitCode "Checking release worktree"
    if ($changes.Count -gt 0) {
        throw "Release build requires a clean worktree. Commit, stash, or remove: $($changes -join '; ')"
    }
}

if (-not (Test-Path -LiteralPath $bootstrapPython)) {
    throw "Bootstrap Python virtual environment not found at $bootstrapPython"
}
if ($ReleaseTag) {
    if ($includeUnityAvatar) { throw "A public release tag requires -AvatarProfile 2D." }
    if ($ReuseCore) { throw "A tagged release build requires a fresh core." }
    & $bootstrapPython (Join-Path $root "scripts\sync_version.py") --release-tag $ReleaseTag
    Assert-LastExitCode "Checking release tag and version"
}
& $bootstrapPython (Join-Path $root "scripts\check_docs.py")
Assert-LastExitCode "Validating release metadata and documentation"

if (-not $includeUnityAvatar -and ($AvatarPackage -or $AvatarPackageSha256)) {
    throw "-AvatarPackage and -AvatarPackageSha256 require -AvatarProfile 3D."
}
if ($includeUnityAvatar) {
    if (-not $AvatarPackage -or -not $AvatarPackageSha256) {
        throw "The private 3D profile requires -AvatarPackage and its independently pinned -AvatarPackageSha256."
    }
    $avatarResource = Join-Path $root ("build\avatar-input\" + [guid]::NewGuid().ToString("N"))
    $avatarReceipt = "$avatarResource.json"
    & $bootstrapPython (Join-Path $root "scripts\avatar_assets.py") install-player `
        --archive $AvatarPackage --sha256 $AvatarPackageSha256 --output $avatarResource --receipt $avatarReceipt
    Assert-LastExitCode "Verifying the private Unity Player package"
    & $bootstrapPython (Join-Path $root "scripts\avatar_assets.py") check-player --player $avatarResource
    Assert-LastExitCode "Checking the Unity Player for source assets"
}

$sourceRecord = Join-Path $root "build\release-source-$([guid]::NewGuid().ToString('N')).json"
& $bootstrapPython (Join-Path $root "scripts\check_preinstaller_app.py") --record-source --output $sourceRecord
Assert-LastExitCode "Recording build sources"

& (Join-Path $PSScriptRoot "prepare-release-python.ps1") `
    -PyAVWheelPath $PyAVWheelPath -SkipDependencyInstall:$SkipDependencyInstall
if (-not $SkipDependencyInstall) {
    npm ci --prefix (Join-Path $root "apps\web")
    Assert-LastExitCode "Installing web dependencies"
    npm ci --prefix $desktop
    Assert-LastExitCode "Installing desktop dependencies"
}

# Generate legal resources once, before either AppOnly staging or NSIS. A fresh
# directory prevents notices removed from the dependency graph leaking in.
$legalBuildId = [guid]::NewGuid().ToString("N")
$legalResource = Join-Path $root "build\legal-resources\$legalBuildId"
New-Item -ItemType Directory -Force -Path $legalResource | Out-Null
Copy-Item -LiteralPath (Join-Path $root "LICENSE"), (Join-Path $root "PRIVACY.md"), (Join-Path $root "THIRD_PARTY_ASSETS.md") -Destination $legalResource
if ($avatarReceipt) { Copy-Item -LiteralPath $avatarReceipt -Destination (Join-Path $legalResource "avatar-component.json") }
& $python (Join-Path $root "scripts\create_dependency_inventory.py") --output (Join-Path $legalResource "licenses")
Assert-LastExitCode "Collecting dependency notices"
$ffmpegReport = Join-Path $legalResource "licenses\ffmpeg\build-profile.json"
& $python (Join-Path $root "scripts\check_ffmpeg_profile.py") --strict --output $ffmpegReport
Assert-LastExitCode "Checking the FFmpeg release profile"

$coreResource = Join-Path $output "neuroasist-core"
$coreExecutable = Join-Path $coreResource "neuroasist-core.exe"
if ($ReuseCore) {
    if (-not (Test-Path -LiteralPath $coreExecutable)) {
        throw "-ReuseCore was requested but the existing PyInstaller output is missing $coreExecutable"
    }
    $packagedSite = Join-Path $coreResource "_internal"
    foreach ($dll in (Get-Content -Raw -LiteralPath $ffmpegReport | ConvertFrom-Json).dlls) {
        $packagedDll = Join-Path $packagedSite $dll.path
        if (-not (Test-Path -LiteralPath $packagedDll -PathType Leaf) -or
                (Get-FileHash -LiteralPath $packagedDll -Algorithm SHA256).Hash -ne $dll.sha256) {
            throw "-ReuseCore found different PyAV DLLs. Rebuild the Python core: $packagedDll"
        }
    }
} else {
    New-Item -ItemType Directory -Force -Path $output | Out-Null
    & $python -m PyInstaller --noconfirm --clean --onedir --name neuroasist-core `
        --paths $root `
        --add-data "$(Join-Path $root 'VERSION');." `
        --add-data "$(Join-Path $root 'apps\protocol');apps\protocol" `
        --add-data "$(Join-Path $root 'apps\backend\app\model_manager\catalog.json');apps\backend\app\model_manager" `
        --add-data "$(Join-Path $root 'apps\backend\docker');apps\backend\docker" `
        --additional-hooks-dir (Join-Path $root "scripts\pyinstaller-hooks") `
        --collect-all silero_vad `
        --collect-all gigaam `
        --collect-all transformers `
        --collect-all huggingface_hub `
        --collect-all num2words `
        --hidden-import transformers.dynamic_module_utils `
        --collect-all onnxruntime `
        --collect-all onnx_asr `
        --collect-all torchaudio `
        --collect-all faster_whisper `
        --collect-all ctranslate2 `
        --collect-all av `
        --exclude-module matplotlib `
        --distpath $output `
        --workpath (Join-Path $releaseBuildRoot "pyinstaller-work") `
        --specpath (Join-Path $releaseBuildRoot "pyinstaller-spec") `
        (Join-Path $root "apps\backend\desktop_entry.py")
    Assert-LastExitCode "Building the Neuro Core sidecar"
    if (-not (Test-Path -LiteralPath $coreExecutable)) {
        throw "PyInstaller onedir output is missing the core executable at $coreExecutable"
    }
}

Remove-CudaLibraries $coreResource

# User-downloaded voice assets must never become installer resources, even
# when reusing an existing core tree. Check before Tauri invokes NSIS.
$modelScanArguments = @("--models-only", "--staging", $coreResource, "--staging", $legalResource)
if ($includeUnityAvatar) { $modelScanArguments += @("--staging", $avatarResource) }
& $python (Join-Path $root "scripts\check_release_artifact.py") @modelScanArguments
Assert-LastExitCode "Checking download-only model delivery"

$smokeScript = Join-Path $root "scripts\smoke_packaged_runtime.ps1"
& $smokeScript -Executable $coreExecutable -ExpectedVersion $version
Assert-LastExitCode "Smoking the packaged core"

# Add the complete onedir tree as a Tauri resource only for the release build.
# The Rust shell launches core/neuroasist-core.exe directly, so Windows does
# not unpack a 442 MB onefile executable on every cold start.
$overridePath = Join-Path $root "build\tauri-release.config.json"
$coreConfigPath = [IO.Path]::GetRelativePath($tauri, $coreResource)
if ([IO.Path]::IsPathFullyQualified($coreConfigPath)) {
    # Tauri normalizes resource paths relative to its project and drops the
    # drive prefix. Stage a copy on the project drive for cross-drive builds.
    $bundleStage = Join-Path $root "build\release-bundle-$legalBuildId"
    New-Item -ItemType Directory -Path $bundleStage | Out-Null
    $bundledCore = Join-Path $bundleStage "neuroasist-core"
    Copy-Item -LiteralPath $coreResource -Destination $bundledCore -Recurse
    $coreConfigPath = [IO.Path]::GetRelativePath($tauri, $bundledCore)
}
$override = @{ bundle = @{ resources = @{} } }
$override.bundle.resources[$coreConfigPath.Replace('\', '/')] = "core"
if ($includeUnityAvatar) {
    $avatarConfigPath = [IO.Path]::GetRelativePath($tauri, $avatarResource).Replace('\', '/')
    $override.bundle.resources[$avatarConfigPath] = "avatar"
}
$override.bundle.resources["../../../build/legal-resources/$legalBuildId"] = "legal"
$buildArguments = @("--config", $overridePath)
if ($includeUnityAvatar) { $buildArguments += @("--features", "unity-avatar") }
if ($AppOnly) {
    $buildArguments += "--no-bundle"
} else {
    $theme = Join-Path $tauri "nsis"
    $themeInputs = Join-Path $root "build\nsis-theme"
    & (Join-Path $theme "build-theme.ps1") -OutputDirectory $themeInputs
    $override.bundle.windows = @{
        nsis = @{
            template = Join-Path $theme "installer.nsi"
            installerHooks = Join-Path $themeInputs "iris-theme-inputs.nsh"
            installerIcon = Join-Path $tauri "icons\icon.ico"
            uninstallerIcon = Join-Path $tauri "icons\icon.ico"
            languages = @("English", "Russian")
        }
    }
}
$override | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8 -LiteralPath $overridePath
$desktopBuildStarted = [DateTime]::UtcNow
npm --prefix $desktop run build -- @buildArguments
Assert-LastExitCode "Building the desktop application"

if ($AppOnly) {
    $applicationDirectory = Join-Path $artifactRoot "$artifactStem-app"
    New-Item -ItemType Directory -Force -Path $applicationDirectory | Out-Null
    if (@(Get-ChildItem -LiteralPath $applicationDirectory -Force).Count -ne 0) {
        throw "Application staging directory must be empty: $applicationDirectory. Choose a new -ArtifactDirectory."
    }
    Copy-Item -LiteralPath (Join-Path $tauriReleaseOutput "neuroasist-desktop.exe") -Destination (Join-Path $applicationDirectory "Iris.exe")
    Copy-Item -LiteralPath $coreResource -Destination (Join-Path $applicationDirectory "core") -Recurse
    if ($includeUnityAvatar) {
        New-Item -ItemType Directory -Path (Join-Path $applicationDirectory "avatar") | Out-Null
        Get-ChildItem -LiteralPath $avatarResource -Force | Where-Object { $_.Name -ne ".gitkeep" -and $_.Name -notlike "*DoNotShip*" } | Copy-Item -Destination (Join-Path $applicationDirectory "avatar") -Recurse
    }
    Get-ChildItem -LiteralPath $legalResource -Force | Copy-Item -Destination $applicationDirectory -Recurse
    & $python (Join-Path $root "scripts\check_preinstaller_app.py") --app $applicationDirectory --source-record $sourceRecord --avatar-profile $AvatarProfile --output (Join-Path $artifactRoot "$artifactStem-app-manifest.json")
    Assert-LastExitCode "Validating the staged application"
    Write-Host "Application candidate without installer: $applicationDirectory"
    return
}

$installerDirectory = Join-Path $tauriReleaseOutput "bundle\nsis"
$expectedInstaller = Join-Path $installerDirectory "Iris_${version}_x64-setup.exe"
$installer = Get-Item -LiteralPath $expectedInstaller -ErrorAction SilentlyContinue
if ($null -eq $installer -or $installer.PSIsContainer -or $installer.LastWriteTimeUtc -lt $desktopBuildStarted) {
    throw "NSIS build did not produce a fresh installer at $expectedInstaller"
}

$signingStatus = "unsigned"
if ($SigningCertificateThumbprint) {
    $signTool = (Get-Command signtool.exe -ErrorAction Stop).Source
    & $signTool sign /sha1 $SigningCertificateThumbprint /fd SHA256 /tr $TimestampUrl /td SHA256 $installer.FullName
    Assert-LastExitCode "Authenticode-signing the NSIS installer"
    $signature = Get-AuthenticodeSignature -LiteralPath $installer.FullName
    if ($signature.Status -ne "Valid") {
        throw "Installer signature is not valid: $($signature.Status) $($signature.StatusMessage)"
    }
    $signingStatus = "authenticode"
}

New-Item -ItemType Directory -Force -Path $artifactRoot | Out-Null
$installerName = if ($includeUnityAvatar) { "PRIVATE-3D-$($installer.Name)" } else { $installer.Name }
$publishedInstaller = Join-Path $artifactRoot $installerName
$manifest = Join-Path $artifactRoot "$artifactStem-release-manifest.json"
if ((Test-Path -LiteralPath $publishedInstaller) -or (Test-Path -LiteralPath $manifest)) {
    throw "Installer output already exists. Choose a new -ArtifactDirectory: $artifactRoot"
}
$releaseValidationArguments = @(
    "--artifact", $installer.FullName,
    "--installer-name", $installerName,
    "--source-record", $sourceRecord,
    "--staging", $coreResource,
    "--staging", $legalResource,
    "--version", $version,
    "--signing-status", $signingStatus,
    "--avatar-profile", $AvatarProfile,
    "--output", $manifest
)
if ($includeUnityAvatar) { $releaseValidationArguments += @("--staging", $avatarResource) }
& $python (Join-Path $root "scripts\check_release_artifact.py") @releaseValidationArguments
Assert-LastExitCode "Validating release artifact contents and manifest"
Copy-Item -LiteralPath $installer.FullName -Destination $publishedInstaller

Write-Host "Release candidate installer: $publishedInstaller"
Write-Host "Release candidate manifest: $manifest"
