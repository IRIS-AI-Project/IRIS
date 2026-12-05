[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $OutputDirectory,
    [switch] $NativeOnly
)

$ErrorActionPreference = "Stop"
$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
$installation = & $vswhere -latest -products "*" -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if ($LASTEXITCODE -ne 0 -or -not $installation) {
    throw "Visual Studio C++ x86 build tools are required for the Iris NSIS interface."
}
$vcvars = Join-Path $installation "VC\Auxiliary\Build\vcvars32.bat"
$source = Join-Path $PSScriptRoot "iris-theme.cpp"

New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$out = (Resolve-Path -LiteralPath $OutputDirectory).Path
$sdkCache = Join-Path (Split-Path -Parent $out) "webview2-sdk"
New-Item -ItemType Directory -Force -Path $sdkCache | Out-Null
$archive = Join-Path $sdkCache "webview2.zip"
$sdkVersion = "1.0.3537.50"
$sdkHash = "5ea526bbd728adda0da4d31219267e96460494a427e4894c4e09d9f320f4b9aa"
if (-not (Test-Path -LiteralPath $archive)) {
    $uri = "https://api.nuget.org/v3-flatcontainer/microsoft.web.webview2/$sdkVersion/microsoft.web.webview2.$sdkVersion.nupkg"
    Invoke-WebRequest -Uri $uri -OutFile $archive
}
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $sdkHash) {
    throw "WebView2 SDK SHA-256 does not match the pinned package."
}
$sdkFiles = Join-Path $sdkCache "files"
Expand-Archive -LiteralPath $archive -DestinationPath $sdkFiles -Force
$sdk = Join-Path $sdkFiles "build/native"
$loader = Join-Path $sdk "x86/WebView2LoaderStatic.lib"
$compile = Join-Path $out "compile.cmd"
@"
@echo off
call "$vcvars" >nul
if errorlevel 1 exit /b 1
cl.exe /nologo /LD /MT /O2 /W4 /EHsc /std:c++17 /utf-8 /DUNICODE /D_UNICODE /I"$sdk\include" /Fo:"$out\IrisTheme.obj" /Fe:"$out\IrisTheme.dll" "$source" "$loader" /link /INCREMENTAL:NO /IMPLIB:"$out\IrisTheme.lib"
"@ | Set-Content -LiteralPath $compile -Encoding ascii
& $env:ComSpec /d /c $compile
if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath (Join-Path $out "IrisTheme.dll") -PathType Leaf)) {
    throw "Compiling the Iris NSIS interface failed."
}

if ($NativeOnly) { return }

$web = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot "../../../web"))
$webOutput = Join-Path $out "web"
Push-Location -LiteralPath $web
try {
    & npm exec -- vite build --mode installer-runtime --outDir $webOutput --emptyOutDir
    $frontendExitCode = $LASTEXITCODE
} finally {
    Pop-Location
}
if ($frontendExitCode -ne 0 -or -not (Test-Path -LiteralPath (Join-Path $webOutput "installer-runtime.html"))) {
    throw "Building the original Iris installer frontend failed."
}
$hooks = Join-Path $PSScriptRoot "iris-theme.nsh"
@"
!define IRIS_PLUGIN_DIR "$out"
!define IRIS_WEB_DIR "$webOutput"
!include "$hooks"
"@ | Set-Content -LiteralPath (Join-Path $out "iris-theme-inputs.nsh") -Encoding utf8
