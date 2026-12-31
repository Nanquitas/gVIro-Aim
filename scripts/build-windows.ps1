# SPDX-License-Identifier: GPL-3.0-or-later
[CmdletBinding()]
param(
    [ValidateSet('Both', 'Standalone', 'Vise')]
    [string] $Variant = 'Both'
)

$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw 'The Windows packages require Windows and the MSVC build tools.'
}

$root = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
$packages = @(
    @{ Variant = 'Standalone'; Directory = 'standalone'; File = 'GyroAim.dll' },
    @{ Variant = 'Vise'; Directory = 'vise'; File = 'GyroAim.asi' }
)

Push-Location -LiteralPath $root
try {
    foreach ($package in $packages) {
        if ($Variant -ne 'Both' -and $Variant -ne $package.Variant) { continue }

        $targetDirectory = Join-Path $root "target/windows/$($package.Directory)"
        $cargoArgs = @('build', '--locked', '--release', '--target', $target,
            '--target-dir', $targetDirectory, '--no-default-features')
        if ($package.Variant -eq 'Vise') { $cargoArgs += @('--features', 'vise') }

        & cargo @cargoArgs
        if ($LASTEXITCODE -ne 0) { throw "The $($package.Variant) build failed ($LASTEXITCODE)." }

        $output = Join-Path $root "target/dist/windows/$($package.Directory)"
        $null = New-Item -ItemType Directory -Force -Path $output
        $binary = Join-Path $output $package.File
        Copy-Item -LiteralPath (Join-Path $targetDirectory "$target/release/GyroAim.dll") -Destination $binary -Force
        Write-Output $binary
    }
} finally {
    Pop-Location
}
