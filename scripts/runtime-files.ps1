function Read-WorkspaceVersion {
    param(
        [string]$CargoTomlPath
    )

    $inWorkspacePackage = $false
    foreach ($line in Get-Content -Path $CargoTomlPath) {
        if ($line -match "^\[workspace\.package\]") {
            $inWorkspacePackage = $true
            continue
        }

        if ($inWorkspacePackage -and $line -match "^\[") {
            break
        }

        if ($inWorkspacePackage -and $line -match "^\s*version\s*=\s*""([^""]+)""") {
            return $Matches[1]
        }
    }

    throw "workspace.package.version was not found in Cargo.toml."
}

function Assert-ScreenBridgeVersion {
    param([string]$Path, [string]$Version)

    $info = (Get-Item -LiteralPath $Path -ErrorAction Stop).VersionInfo
    $numeric = [version](($Version -split "[-+]", 2)[0] + ".0")
    # Inno Setup дополняет текстовые значения пробелами до фиксированной длины.
    if (([string]$info.ProductVersion).Trim() -cne $Version -or
        ([string]$info.FileVersion).Trim() -cne $Version -or
        $info.ProductVersionRaw -ne $numeric -or $info.FileVersionRaw -ne $numeric) {
        throw "Expected ScreenBridge $Version in Windows file properties at $Path."
    }
}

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

function Assert-ScreenBridgeX64 {
    param([string]$Path)
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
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

function Get-ValidatedVcRuntime {
    param([string]$Directory, [string[]]$Names)

    $root = Resolve-VcRedistDirectory $Directory
    $version = $null
    foreach ($name in $Names) {
        $path = Join-Path -Path $root -ChildPath $name
        $file = Get-Item -LiteralPath $path
        Assert-ScreenBridgeX64 $path
        $signature = Get-AuthenticodeSignature -LiteralPath $path
        if ($signature.Status -ne "Valid" -or $signature.SignerCertificate.Subject -notmatch "(^|,\s*)O=Microsoft Corporation(,|$)") {
            throw "Expected a valid Microsoft signature for $path."
        }
        $current = [version]$file.VersionInfo.FileVersion
        if ($current.Major -ne 14 -or ($version -and $current -ne $version)) {
            throw "Use one matching set of Microsoft VC++ 14.x runtime DLLs."
        }
        $version = $current
    }
    Write-Host "Microsoft VC++ x64 runtime $version verified."
    return $root
}
