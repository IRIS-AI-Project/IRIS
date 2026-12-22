[CmdletBinding()]
param(
    [switch]$SkipDependencyInstall,
    [ValidateSet("2D")]
    [string]$AvatarProfile = "2D",
    [switch]$RequireCleanWorktree,
    [string]$ArtifactDirectory = "artifacts"
)
$ErrorActionPreference = "Stop"
& (Join-Path $PSScriptRoot "build-desktop-release.ps1") -AppOnly -AvatarProfile $AvatarProfile -SkipDependencyInstall:$SkipDependencyInstall `
    -RequireCleanWorktree:$RequireCleanWorktree -ArtifactDirectory $ArtifactDirectory
if ($LASTEXITCODE -ne 0) { throw "Application preparation failed." }
