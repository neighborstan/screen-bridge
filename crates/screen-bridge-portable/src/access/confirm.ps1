# This process runs as the interactive user. Only Windows netsh.exe
# requests elevation. No script, configuration or working directory in
# the application folder is passed to the elevated process.
$ErrorActionPreference = "Stop"
try {
    $hostFile = Get-Item -LiteralPath $env:SCREENBRIDGE_HOST_PATH -Force
    $userId = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    if ($hostFile.Name -ne "screen-bridge-host.exe" -or $hostFile.Directory.Name -ne "bin" -or
        $hostFile.PSIsContainer -or $hostFile.LinkType -or
        [IO.DriveInfo]::new($hostFile.Directory.Root.FullName).DriveType -ne "Fixed" -or
        $hostFile.GetAccessControl().GetOwner([Security.Principal.SecurityIdentifier]).Value -ne $userId) {
        exit 13
    }
    $system = [Environment]::SystemDirectory
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = [IO.Path]::Combine($system, "netsh.exe")
    $info.WorkingDirectory = $system
    $info.UseShellExecute = $true
    $info.Verb = "runas"
    $info.Arguments = $env:SCREENBRIDGE_RULE
    $info.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
    $child = [Diagnostics.Process]::Start($info)
    if (!$child.WaitForExit(30000)) { exit 1 }
    exit $child.ExitCode
} catch {
    $cause = $_.Exception.GetBaseException()
    if ($cause -is [ComponentModel.Win32Exception]) { exit $cause.NativeErrorCode }
    exit 1
}
