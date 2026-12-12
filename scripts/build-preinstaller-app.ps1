[CmdletBinding()]
param(
    [switch]$SkipDependencyInstall,
    [switch]$SkipAvatarBuild,
    [ValidateSet("2D", "3D")]
    [string]$AvatarProfile = "2D",
    [string]$AvatarPackage,
    [string]$AvatarPackageSha256,
    [switch]$RequireCleanWorktree,
    [string]$ArtifactDirectory = "artifacts",
    [string]$PyAVWheelPath
)
$ErrorActionPreference = "Stop"
if ($AvatarProfile -eq "3D" -and -not $SkipAvatarBuild -and -not $AvatarPackage) {
    & (Join-Path $PSScriptRoot "../apps/avatar-unity/scripts/build-windows.ps1")
    if ($LASTEXITCODE -ne 0) { throw "Unity application preparation failed." }
}
& (Join-Path $PSScriptRoot "build-desktop-release.ps1") -AppOnly -AvatarProfile $AvatarProfile -SkipDependencyInstall:$SkipDependencyInstall `
    -RequireCleanWorktree:$RequireCleanWorktree -ArtifactDirectory $ArtifactDirectory `
    -AvatarPackage $AvatarPackage -AvatarPackageSha256 $AvatarPackageSha256 -PyAVWheelPath $PyAVWheelPath
if ($LASTEXITCODE -ne 0) { throw "Application preparation failed." }
