param(
    [string]$Configuration = "debug",
    [string]$Target = "x86_64-pc-windows-msvc",
    [string]$Triplet,
    [string]$VcpkgRoot = $env:VCPKG_ROOT,
    [string]$VcpkgInstalledRoot = $env:VCPKG_INSTALLED_DIR,
    [string[]]$Features = @(),
    [switch]$Package,
    [switch]$NoDefaultFeatures,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$CargoArgs = @()
)

$ErrorActionPreference = "Stop"

$architecture = switch ($Target) {
    "x86_64-pc-windows-msvc" { "amd64" }
    "i686-pc-windows-msvc" { "x86" }
}
if ([string]::IsNullOrWhiteSpace($Triplet)) {
    $Triplet = if ($architecture -eq "x86") { "x86-windows-static" } else { "x64-windows-static" }
}
if ($Package -and $Configuration -ne "release") {
    throw "Packaging requires a Release build."
}
if ($Package -and -not $architecture) {
    throw "Unsupported Windows packaging target '$Target'"
}

$repoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
Set-Location $repoRoot

if ([string]::IsNullOrWhiteSpace($VcpkgRoot)) {
    $VcpkgRoot = Join-Path (Split-Path $repoRoot -Parent) "vcpkg"
}

$VcpkgRoot = [System.IO.Path]::GetFullPath($VcpkgRoot)
if ([string]::IsNullOrWhiteSpace($VcpkgInstalledRoot)) {
    $VcpkgInstalledRoot = Join-Path $VcpkgRoot "installed"
}

$VcpkgInstalledRoot = [System.IO.Path]::GetFullPath($VcpkgInstalledRoot)
$vcpkgTripletRoot = Join-Path $VcpkgInstalledRoot $Triplet
$turbojpegLibDir = Join-Path $vcpkgTripletRoot "lib"
$turbojpegIncludeDir = Join-Path $vcpkgTripletRoot "include"

if (-not (Test-Path $VcpkgRoot)) {
    throw "VCPKG_ROOT does not exist: $VcpkgRoot. Run build/windows/bootstrap-vcpkg.ps1 first."
}

if (-not (Test-Path $turbojpegLibDir) -or -not (Test-Path $turbojpegIncludeDir)) {
    throw "vcpkg triplet is not installed at $vcpkgTripletRoot. Run build/windows/bootstrap-vcpkg.ps1 first."
}

$env:VCPKG_ROOT = $VcpkgRoot
$env:VCPKG_DEFAULT_TRIPLET = $Triplet
$env:VCPKG_INSTALLED_DIR = $VcpkgInstalledRoot
$env:TURBOJPEG_SOURCE = "explicit"
$env:TURBOJPEG_LIB_DIR = $turbojpegLibDir
$env:TURBOJPEG_INCLUDE_DIR = $turbojpegIncludeDir
if ($architecture -eq "x86") {
    # audiopus_sys otherwise chooses its bundled library using the host architecture.
    $env:OPUS_LIB_DIR = $turbojpegLibDir
    $env:OPUS_STATIC = "1"
}

$cargoCommand = @("build", "--locked", "-j16", "--target", $Target)
if ($NoDefaultFeatures) { $cargoCommand += "--no-default-features" }

if ($Configuration -eq "release") {
    $cargoCommand += "--release"
} elseif ($Configuration -ne "debug") {
    throw "Unsupported configuration '$Configuration'. Use 'debug' or 'release'."
}

if ($Features.Count -gt 0) {
    $cargoCommand += "--features"
    $cargoCommand += ($Features -join ",")
}

$cargoCommand += $CargoArgs

cargo @cargoCommand
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

if ($Package) {
    $metadata = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
    $packageInfo = $metadata.packages | Where-Object { $_.name -eq "one-kvm" } | Select-Object -First 1

    if ($null -eq $packageInfo -or [string]::IsNullOrWhiteSpace($packageInfo.version)) {
        throw "Failed to resolve version from Cargo metadata"
    }

    $sourcePath = Join-Path $repoRoot "target/$Target/release/one-kvm.exe"
    $targetName = "one-kvm_{0}_{1}.exe" -f $packageInfo.version, $architecture
    $targetPath = Join-Path $repoRoot "target/$Target/release/$targetName"

    if (-not (Test-Path $sourcePath)) {
        throw "Windows binary not found: $sourcePath"
    }

    Copy-Item $sourcePath $targetPath
    Write-Host $targetPath
}
