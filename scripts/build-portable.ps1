[CmdletBinding()]
param(
    [string]$GStreamerRoot = "",
    [string]$VcRedistDir = "",
    [switch]$SkipCargoBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Resolve-VcRedistDirectory {
    param([string]$Directory)

    if ($Directory) {
        return (Resolve-Path -LiteralPath $Directory).ProviderPath
    }

    $paths = @()
    if ($env:VCToolsRedistDir) {
        $paths += Join-Path -Path $env:VCToolsRedistDir -ChildPath "x64\Microsoft.VC*.CRT"
    }
    foreach ($root in $env:ProgramFiles, ${env:ProgramFiles(x86)}) {
        if ($root) {
            $paths += "$root\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT"
        }
    }
    $candidate = Get-ChildItem -Path $paths -Directory -ErrorAction SilentlyContinue |
        Sort-Object -Property { $_.Parent.Parent.Name -as [version] } -Descending |
        Select-Object -First 1
    if (-not $candidate) {
        throw "Visual C++ x64 runtime not found. Pass -VcRedistDir pointing to the Visual Studio x64\Microsoft.VC143.CRT directory."
    }
    return $candidate.FullName
}

function Invoke-PortableCargoBuild {
    param([string[]]$BuildArguments)

    # Берем только артефакты текущего запуска Cargo, даже если изменен каталог сборки.
    $executables = @{}
    cargo build --locked --release @BuildArguments --message-format=json-render-diagnostics |
        ForEach-Object {
            $event = ConvertFrom-Json -InputObject $_
            if ($event.reason -eq "compiler-artifact" -and $event.executable) {
                $executables[$event.target.name] = $event.executable
            }
        }
    if ($LASTEXITCODE -ne 0) {
        throw "Cargo build failed with exit code $LASTEXITCODE."
    }
    return $executables
}

function Add-PortableFile {
    param([string]$Path, [string]$Entry)

    $file = Get-Item -LiteralPath $Path
    if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a regular file at $Path."
    }
    if ($file.Extension -in ".exe", ".dll") {
        $reader = [IO.BinaryReader]::new($file.OpenRead())
        try {
            $reader.BaseStream.Position = 0x3c
            $reader.BaseStream.Position = $reader.ReadUInt32()
            if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
                throw "Expected an x64 Windows binary at $Path."
            }
        } finally {
            $reader.Dispose()
        }
    }
    $files.Add($Entry.Replace("\", "/"), $file.FullName)
}

function Add-GStreamerRuntime {
    param([string]$Root)

    # Плагины выбираются при запуске по возможностям видеокарты конкретного ПК.
    foreach ($directory in "bin", "lib/gstreamer-1.0") {
        $source = Join-Path -Path $Root -ChildPath $directory
        foreach ($file in Get-ChildItem -LiteralPath $source -File -Filter "*.dll") {
            if ($file.Name -notin $crtFiles) {
                Add-PortableFile $file.FullName "$directory/$($file.Name)"
            }
        }
    }
    foreach ($path in "bin/gspawn-win64-helper.exe", "bin/gspawn-win64-helper-console.exe",
        "libexec/gstreamer-1.0/gst-plugin-scanner.exe", "etc/ssl/certs/ca-certificates.crt") {
        Add-PortableFile (Join-Path -Path $Root -ChildPath $path) $path
    }
    foreach ($directory in "etc/fonts", "share/glib-2.0/schemas", "share/licenses") {
        $source = Join-Path -Path $Root -ChildPath $directory
        foreach ($file in Get-ChildItem -LiteralPath $source -File -Recurse) {
            if ($file.Extension -in "", ".conf", ".dtd", ".xml", ".compiled", ".md", ".txt", ".1", ".chromium", ".Xiph") {
                $relative = $file.FullName.Substring($source.Length + 1)
                Add-PortableFile $file.FullName "$directory/$relative"
            }
        }
    }
    foreach ($path in "bin/gstreamer-1.0-0.dll", "bin/gstrtspserver-1.0-0.dll",
        "lib/gstreamer-1.0/gstcoreelements.dll", "lib/gstreamer-1.0/gstd3d11.dll",
        "lib/gstreamer-1.0/gstrtsp.dll", "lib/gstreamer-1.0/gstx264.dll") {
        if (-not $files.ContainsKey($path)) {
            throw "Required GStreamer runtime file missing: $path"
        }
    }
}

function Write-PortablePayload {
    param([string]$Path)

    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $timestamp = [DateTimeOffset]::new(2000, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
    $archive = [IO.Compression.ZipFile]::Open($Path, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($item in $files.GetEnumerator()) {
            $entry = $archive.CreateEntry($item.Key, [IO.Compression.CompressionLevel]::Optimal)
            $entry.LastWriteTime = $timestamp
            $source = [IO.File]::OpenRead($item.Value)
            try {
                $output = $entry.Open()
                try {
                    $source.CopyTo($output)
                } finally {
                    $output.Dispose()
                }
            } finally {
                $source.Dispose()
            }
        }
    } finally {
        $archive.Dispose()
    }
}

$projectRoot = Split-Path -Path $PSScriptRoot -Parent
$target = Join-Path -Path $projectRoot -ChildPath "target"
$dist = Join-Path -Path $projectRoot -ChildPath "dist"
$destination = Join-Path -Path $dist -ChildPath "ScreenBridge.exe"
$triple = "x86_64-pc-windows-msvc"
$lastLauncher = Join-Path -Path $target -ChildPath "$triple\release\screen-bridge-portable.exe"
$buildId = [guid]::NewGuid().ToString("N")
$payload = Join-Path -Path $target -ChildPath "portable-$buildId.zip"
$candidate = Join-Path -Path $target -ChildPath "portable-$buildId.tmp"
$crtFiles = "vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll"
$files = [Collections.Generic.SortedDictionary[string,string]]::new([StringComparer]::OrdinalIgnoreCase)
$savedEnvironment = @{}
foreach ($name in "PATH", "GSTREAMER_1_0_ROOT_MSVC_X86_64", "GSTREAMER_ROOT_X86_64",
    "PKG_CONFIG_PATH", "GIO_MODULE_DIR", "SCREENBRIDGE_PORTABLE_PAYLOAD",
    "CARGO_TARGET_DIR", "CARGO_ENCODED_RUSTFLAGS", "RUSTFLAGS") {
    $savedEnvironment[$name] = [Environment]::GetEnvironmentVariable($name)
}

Push-Location -LiteralPath $projectRoot
try {
    foreach ($directory in $target, $dist) {
        if ([IO.Directory]::CreateDirectory($directory).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Refusing to publish through a linked directory: $directory"
        }
    }
    # До успешной сборки предыдущий EXE остается доступным.
    $replace = Test-Path -LiteralPath $destination
    if ($replace) {
        $existing = Get-Item -LiteralPath $destination
        if ($existing.PSIsContainer -or ($existing.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            -not (Test-Path -LiteralPath $lastLauncher -PathType Leaf) -or
            (Get-FileHash -LiteralPath $destination).Hash -ne (Get-FileHash -LiteralPath $lastLauncher).Hash) {
            throw "Refusing to replace an unrecognized $destination. Move the file before rebuilding."
        }
        $previousHash = (Get-FileHash -LiteralPath $destination).Hash
    }

    $crt = Resolve-VcRedistDirectory $VcRedistDir
    foreach ($name in $crtFiles) {
        Add-PortableFile (Join-Path -Path $crt -ChildPath $name) "bin/$name"
    }
    if ($GStreamerRoot -and -not (Test-Path -LiteralPath "$GStreamerRoot\bin\gst-launch-1.0.exe" -PathType Leaf)) {
        throw "GStreamer MSVC x64 was not found at $GStreamerRoot."
    }
    & "$PSScriptRoot\env-gstreamer.ps1" -Root $GStreamerRoot
    Add-GStreamerRuntime $env:GSTREAMER_1_0_ROOT_MSVC_X86_64
    Add-PortableFile "LICENSE" "LICENSE"
    foreach ($role in "host", "viewer") {
        $example = "config/$role.example.toml"
        Add-PortableFile $example $example
    }

    $env:CARGO_TARGET_DIR = $target
    if ($SkipCargoBuild) {
        Write-Warning "Reusing existing Host and Viewer binaries for local development."
        $apps = @{
            "screen-bridge-host" = "$target\release\screen-bridge-host.exe"
            "screen-bridge-viewer" = "$target\release\screen-bridge-viewer.exe"
        }
    } else {
        $apps = Invoke-PortableCargoBuild @("-p", "screen-bridge-host", "-p", "screen-bridge-viewer")
    }
    foreach ($app in "screen-bridge-host", "screen-bridge-viewer") {
        Add-PortableFile $apps[$app] "bin/$app.exe"
    }

    Write-Host "Packing $($files.Count) portable runtime files."
    Write-PortablePayload $payload
    $env:SCREENBRIDGE_PORTABLE_PAYLOAD = $payload
    $env:CARGO_ENCODED_RUSTFLAGS = $null
    $env:RUSTFLAGS = "-C target-feature=+crt-static"
    $launcher = Invoke-PortableCargoBuild @("-p", "screen-bridge-portable", "--target", $triple)
    [IO.File]::Copy($launcher["screen-bridge-portable"], $candidate)
    if ($replace) {
        if ((Get-FileHash -LiteralPath $destination).Hash -ne $previousHash) {
            throw "ScreenBridge.exe changed during the build. Keeping the existing file."
        }
        [IO.File]::Replace($candidate, $destination, [NullString]::Value)
    } else {
        [IO.File]::Move($candidate, $destination)
    }
    Write-Host "Portable build: $destination"
    Write-Host "SHA-256: $((Get-FileHash -LiteralPath $destination).Hash)"
} finally {
    Pop-Location
    foreach ($name in $savedEnvironment.Keys) {
        if ($null -eq $savedEnvironment[$name]) {
            Remove-Item -LiteralPath "Env:$name" -ErrorAction SilentlyContinue
        } else {
            [Environment]::SetEnvironmentVariable($name, $savedEnvironment[$name])
        }
    }
    [IO.File]::Delete($payload)
    [IO.File]::Delete($candidate)
}
