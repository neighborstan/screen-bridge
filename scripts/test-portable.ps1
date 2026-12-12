#Requires -Version 7.0
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

. "$PSScriptRoot\runtime-files.ps1"

function Assert-PortableExecutable {
    param([string]$Path)

    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        $reader.BaseStream.Position = 0x3c
        $pe = $reader.ReadUInt32()
        $reader.BaseStream.Position = $pe
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw "Expected a Windows x64 executable."
        }
        # IMAGE_OPTIONAL_HEADER64.Subsystem = IMAGE_SUBSYSTEM_WINDOWS_GUI.
        $reader.BaseStream.Position = $pe + 24 + 68
        if ($reader.ReadUInt16() -ne 2) {
            throw "The portable launcher must use the Windows GUI subsystem."
        }
    } finally {
        $reader.Dispose()
    }
}

function Get-PortableRuntime {
    $cache = Join-Path -Path $sandbox -ChildPath "ScreenBridge\Portable\runtime"
    $copies = @(Get-ChildItem -LiteralPath $cache -Directory -Force)
    if ($copies.Count -ne 1 -or $copies[0].Name -cne "current" -or
        ($copies[0].Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a single, stable runtime directory named current."
    }
    $root = $copies[0].FullName
    foreach ($path in ".screenbridge-v1", "bin/screen-bridge-host.exe", "bin/screen-bridge-viewer.exe",
        "bin/vcruntime140.dll", "bin/vcruntime140_1.dll", "bin/msvcp140.dll",
        "libexec/gstreamer-1.0/gst-plugin-scanner.exe", "config/host.example.toml",
        "config/viewer.example.toml", "LICENSE") {
        if (-not (Test-Path -LiteralPath (Join-Path -Path $root -ChildPath $path) -PathType Leaf)) {
            throw "Missing runtime file: $path"
        }
    }
    return $root
}

function Wait-PortableHost {
    param([Diagnostics.Process]$Process, [int]$Port)

    $timer = [Diagnostics.Stopwatch]::StartNew()
    $lines = [Text.StringBuilder]::new()
    while ($true) {
        $remaining = 60000 - $timer.ElapsedMilliseconds
        $line = $Process.StandardOutput.ReadLineAsync()
        if ($remaining -le 0 -or -not $line.Wait([int]$remaining)) {
            throw "Host did not become ready in 60 seconds."
        }
        if ($null -eq $line.Result) {
            break
        }
        [void]$lines.AppendLine($line.Result)
        if ($line.Result -eq "Bind: 127.0.0.1:$Port") {
            break
        }
    }
    return $lines.ToString()
}

function Invoke-PortableSmokeProcess {
    param(
        [string]$Path,
        [ValidateSet("Check", "Host", "Viewer", "Diagnose")]
        [string]$Role,
        [string]$Config,
        [int]$Port
    )

    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $Path
    $start.WorkingDirectory = $sandbox
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
    $start.StandardOutputEncoding = $start.StandardErrorEncoding = [Text.Encoding]::UTF8
    $start.Environment.Clear()
    foreach ($name in "SystemRoot", "SystemDrive", "WINDIR", "ComSpec", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE") {
        $start.Environment[$name] = [Environment]::GetEnvironmentVariable($name)
    }
    foreach ($name in "LOCALAPPDATA", "APPDATA", "USERPROFILE", "TEMP", "TMP", "XDG_CACHE_HOME") {
        $start.Environment[$name] = $sandbox
    }
    $start.Environment["PATH"] = "$env:SystemRoot\System32;$env:SystemRoot"
    if ($Role -eq "Check") {
        $start.Arguments = "--check"
    } else {
        # При прямом запуске роли ее scanner также должен найти библиотеки из bin.
        $start.Environment["PATH"] = [IO.Path]::GetDirectoryName($Path) + ";" + $start.Environment["PATH"]
        $start.Arguments = if ($Role -eq "Diagnose") { "--diagnose --config -" } else { "--config -" }
    }

    $child = [Diagnostics.Process]::Start($start)
    try {
        $stderr = $child.StandardError.ReadToEndAsync()
        $prefix = ""
        if ($Role -ne "Check") {
            $child.StandardInput.Write($Config + [char]0)
            $child.StandardInput.Flush()
        }
        if ($Role -eq "Host") {
            $prefix = Wait-PortableHost $child $Port
        }
        $stdout = $child.StandardOutput.ReadToEndAsync()
        if ($Role -ne "Viewer") {
            $child.StandardInput.Close()
        }
        $timeout = if ($Role -eq "Check") { 90000 } elseif ($Role -eq "Diagnose") { 30000 } else { 10000 }
        if (-not $child.WaitForExit($timeout) -or -not $stdout.Wait(5000) -or -not $stderr.Wait(5000)) {
            throw "$Role did not stop in time."
        }
        $text = $prefix + $stdout.Result + $stderr.Result
        if ($text.Contains($token) -or $text.Contains($basic)) {
            throw "$Role exposed a test credential in its output."
        }
        if ($Role -eq "Diagnose") {
            if ($stdout.Result -notmatch "(?s)--- ScreenBridge ---\r?\n(.+?)\r?\n--- End ScreenBridge ---") {
                throw "Missing or incomplete diagnostic report. Exit code $($child.ExitCode)."
            }
            return [pscustomobject]@{ Report = $Matches[1]; ExitCode = $child.ExitCode }
        }
        if ($Role -eq "Viewer") {
            if ($child.ExitCode -eq 0 -or -not $text.Contains("127.0.0.1:$Port") -or -not $text.Contains("TCP")) {
                throw "Expected a Viewer TCP preflight error. Exit code $($child.ExitCode). $text"
            }
        } elseif ($child.ExitCode -ne 0) {
            throw "$Role failed with exit code $($child.ExitCode). $text"
        } elseif ($Role -eq "Host" -and (-not $prefix.Contains("ScreenBridge host is ready.") -or
            -not $prefix.Contains("Bind: 127.0.0.1:$Port"))) {
            throw "Host did not report the expected loopback endpoint. $text"
        }
    } finally {
        try {
            if (-not $child.HasExited) {
                $child.Kill($true)
                if (-not $child.WaitForExit(5000)) {
                    throw "Failed to stop the $Role test process."
                }
            }
        } finally {
            $child.Dispose()
        }
    }
}

function Test-PortableDiagnostics {
    param([Net.Sockets.Socket]$Listener, [string]$HostConfig, [string]$ViewerConfig)

    $hostPath = "$runtime\bin\screen-bridge-host.exe"
    $viewerPath = "$runtime\bin\screen-bridge-viewer.exe"
    foreach ($path in $hostPath, $viewerPath) {
        $bad = Invoke-PortableSmokeProcess $path "Diagnose" "access_token = `"$token"
        if ($bad.ExitCode -ne 1 -or $bad.Report -notmatch "^\[CONFIG_TOML\] [^\r\n]+$") {
            throw "Malformed TOML must stop diagnostics before probing default settings."
        }
    }

    # Указываем вместо каталога логов существующий файл. Проверка не должна его открывать.
    $noLogs = "`n[logging]`ndirectory = `"ScreenBridge.exe`""
    $endpoint = "127.0.0.1:$($Listener.LocalEndPoint.Port)"
    $Listener.Listen(1)
    $result = Invoke-PortableSmokeProcess $hostPath "Diagnose" ($HostConfig + $noLogs)
    if (-not $result.Report.Contains("[HOST_LOCAL]") -or -not $result.Report.Contains($endpoint) -or
        -not $result.Report.Contains("[HOST_VIDEO_OK]") -or $result.Report.Contains("[FIREWALL_")) {
        throw "Unexpected loopback Host report. $($result.Report)"
    }
    if ($result.Report.Contains("[PORT_UNKNOWN]") -and $result.ExitCode -eq 0) {
        Write-Warning "Windows did not report port ownership. Skipping the PORT_BUSY assertion."
    } elseif (-not $result.Report.Contains("[PORT_BUSY]") -or $result.ExitCode -ne 1) {
        throw "Host did not detect the other listener. $($result.Report)"
    }

    $url = $ViewerConfig.Replace("127.0.0.1", "rtsp://viewer:$token@127.0.0.1/screen")
    $bad = Invoke-PortableSmokeProcess $viewerPath "Diagnose" $url
    if ($bad.ExitCode -ne 1 -or $bad.Report -notmatch "^\[CONFIG_FIELD\] .*connection\.host" -or
        $Listener.Poll(0, [Net.Sockets.SelectMode]::SelectRead)) {
        throw "Viewer must reject credentials in the host field before connecting."
    }

    $result = Invoke-PortableSmokeProcess $viewerPath "Diagnose" ($ViewerConfig + $noLogs)
    if ($result.ExitCode -ne 0 -or -not $result.Report.Contains("[VIEWER_LOCAL]") -or
        -not $result.Report.Contains("[TCP_OK]") -or -not $result.Report.Contains($endpoint) -or
        -not $result.Report.Contains("[VIEWER_VIDEO_OK]") -or
        -not $Listener.Poll(1000000, [Net.Sockets.SelectMode]::SelectRead)) {
        throw "Viewer did not probe the test listener. $($result.Report)"
    }
    $client = $Listener.Accept()
    try {
        $client.ReceiveTimeout = 1000
        if ($client.Receive([byte[]]::new(1)) -ne 0 -or $Listener.Poll(0, [Net.Sockets.SelectMode]::SelectRead)) {
            throw "Expected a single TCP-only check with no application data."
        }
    } finally {
        $client.Dispose()
    }
    Write-Host "[PASS] Host and Viewer diagnostics without writable logs, streaming or credentials on the wire."
}

if (-not $IsWindows) {
    throw "This test requires Windows."
}
$project = Split-Path -Path $PSScriptRoot -Parent
$artifact = Join-Path -Path $project -ChildPath "dist\ScreenBridge.exe"
Assert-PortableExecutable $artifact
$version = Read-WorkspaceVersion -CargoTomlPath (Join-Path $project "Cargo.toml")
Assert-ScreenBridgeVersion -Path $artifact -Version $version
Write-Host "[PASS] Windows file and product versions match ScreenBridge $version."
$target = [IO.Directory]::CreateDirectory((Join-Path -Path $project -ChildPath "target"))
if ($target.Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw "Refusing to test in a linked target directory."
}
$name = "Тест portable " + [guid]::NewGuid().ToString("N")
$sandbox = (New-Item -ItemType Directory -Path $target.FullName -Name $name).FullName
try {
    $token = [guid]::NewGuid().ToString("N")
    $basic = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes("viewer:$token"))
    $launcher = Join-Path -Path $sandbox -ChildPath "ScreenBridge.exe"
    [IO.File]::Copy($artifact, $launcher)
    Invoke-PortableSmokeProcess $launcher "Check"
    $runtime = Get-PortableRuntime
    $sample = Join-Path -Path $runtime -ChildPath "config\host.example.toml"
    # Меняем только время файла. Повторная распаковка сбросит контрольное значение.
    $marker = [DateTime]::new(2001, 1, 1, 0, 0, 0, [DateTimeKind]::Utc)
    [IO.File]::SetLastWriteTimeUtc($sample, $marker)
    Invoke-PortableSmokeProcess $launcher "Check"
    if ((Get-PortableRuntime) -ne $runtime -or [IO.File]::GetLastWriteTimeUtc($sample) -ne $marker) {
        throw "The second launch did not reuse the original runtime."
    }
    Write-Host "[PASS] Fresh extraction and cache reuse without a developer PATH."

    $reservation = [Net.Sockets.Socket]::new([Net.Sockets.AddressFamily]::InterNetwork,
        [Net.Sockets.SocketType]::Stream, [Net.Sockets.ProtocolType]::Tcp)
    try {
        $reservation.Bind([Net.IPEndPoint]::new([Net.IPAddress]::Loopback, 0))
        $port = $reservation.LocalEndPoint.Port
    } finally {
        $reservation.Dispose()
    }
    $hostConfig = @"
[server]
bind_ip = "127.0.0.1"
port = $port
[security]
allow_subnet = "127.0.0.1/32"
access_token = "$token"
"@
    Invoke-PortableSmokeProcess "$runtime\bin\screen-bridge-host.exe" "Host" $hostConfig $port
    Write-Host "[PASS] Loopback Host accepted stdin and stopped on EOF."

    # После остановки Host держим порт занятым без Listen. Viewer не получит видео.
    $blocked = [Net.Sockets.Socket]::new([Net.Sockets.AddressFamily]::InterNetwork,
        [Net.Sockets.SocketType]::Stream, [Net.Sockets.ProtocolType]::Tcp)
    try {
        $blocked.ExclusiveAddressUse = $true
        $blocked.Bind([Net.IPEndPoint]::new([Net.IPAddress]::Loopback, $port))
        $viewerConfig = @"
[connection]
host = "127.0.0.1"
port = $port
access_token = "$token"
"@
        Invoke-PortableSmokeProcess "$runtime\bin\screen-bridge-viewer.exe" "Viewer" $viewerConfig $port
        Test-PortableDiagnostics $blocked $hostConfig $viewerConfig
    } finally {
        $blocked.Dispose()
    }
    foreach ($role in "host", "viewer") {
        $logs = @(Get-ChildItem -LiteralPath "$sandbox\logs" -File -Filter "$role.log*")
        if (-not $logs) {
            throw "Missing $role log."
        }
        foreach ($log in $logs) {
            $content = [IO.File]::ReadAllText($log.FullName)
            if ($content.Contains($token) -or $content.Contains($basic)) {
                throw "A test credential was logged by $role."
            }
        }
    }
    Write-Host "[PASS] Viewer reached TCP preflight after Host stopped. No test credential found."
} finally {
    $actual = (Resolve-Path -LiteralPath $sandbox).ProviderPath
    $target.Refresh()
    if (($target.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        [IO.Path]::GetDirectoryName($actual) -ne $target.FullName -or
        [IO.Path]::GetFileName($actual) -ne $name -or
        ((Get-Item -LiteralPath $actual).Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Get-ChildItem -LiteralPath $actual -Force -Recurse -Attributes ReparsePoint | Select-Object -First 1)) {
        throw "Unsafe test path. Refusing recursive cleanup."
    }
    Remove-Item -LiteralPath $actual -Recurse -Force
}
