# Called by inspect_host with typed IPv4 and port. Never execute config text.
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$ip = $env:SCREENBRIDGE_CHECK_IP
$port = [int]$env:SCREENBRIDGE_CHECK_PORT
$mode = $env:SCREENBRIDGE_CHECK_MODE
$label = $env:SCREENBRIDGE_CHECK_LABEL
$result = @{}

function Read-Network {
    $addresses = @(Get-NetIPAddress -IPAddress $ip -AddressFamily IPv4 -AddressState Preferred)
    if ($addresses.Count -ne 1) { throw "Ambiguous address" }
    $address = $addresses[0]
    $profiles = @(Get-NetConnectionProfile -InterfaceIndex $address.InterfaceIndex)
    if ($profiles.Count -ne 1 -or $profiles[0].IPv4Connectivity -notin "Internet", "LocalNetwork", "Subnet") {
        throw "Ambiguous network"
    }
    $connection = $profiles[0]
    $category = [string]$connection.NetworkCategory
    if ($category -eq "DomainAuthenticated") { $category = "Domain" }
    # InstanceID identifies the adapter here. NetworkId also changes when switching networks.
    $id = ""
    try {
        $adapter = [guid]$connection.InstanceID
        $connected = @([Windows.Networking.Connectivity.NetworkInformation, Windows.Networking.Connectivity, ContentType=WindowsRuntime]::GetConnectionProfiles() |
            Where-Object { $_.NetworkAdapter.NetworkAdapterId -eq $adapter -and $_.GetNetworkConnectivityLevel() -ne "None" })
        if ($connected.Count -eq 1) {
            $network = [guid]$connected[0].NetworkAdapter.NetworkItem.NetworkId
            if ($network -ne [guid]::Empty -and $adapter -ne [guid]::Empty) { $id = "$adapter-$network" }
        }
    } catch { $id = "" }
    @{
        alias = [string]$address.InterfaceAlias
        prefix = [int]$address.PrefixLength
        profile = $category
        id = $id
    }
}

if ($mode -eq "Watch") {
    $closed = [Console]::OpenStandardInput().ReadAsync([byte[]]::new(1), 0, 1)
    while (!$closed.IsCompleted) {
        $network = Read-Network
        if ($network.profile -ne "Private" -or !$network.id -or $network.id -cne $env:SCREENBRIDGE_CHECK_ID -or
            $network.alias -cne $env:SCREENBRIDGE_CHECK_ALIAS -or $network.prefix -ne [int]$env:SCREENBRIDGE_CHECK_PREFIX) { break }
        [Console]::WriteLine("1")
        if ($closed.Wait(1500)) { break }
    }
    exit
}

if ($ip -notlike "127.*") {
    try { $result.network = Read-Network } catch { $result.network = $null }
}
if ($mode -eq "Network" -or ($mode -eq "Access" -and $result.network.profile -ne "Private")) {
    ConvertTo-Json -InputObject $result -Depth 6 -Compress
    exit
}

try {
    $result.listeners = @(Get-NetTCPConnection -State Listen | Where-Object {
        $_.LocalPort -eq $port -and $_.LocalAddress -in $ip, "0.0.0.0", "::"
    } | ForEach-Object {
        # An IPv6 wildcard alone is not proof of an IPv4 listener.
        if ($_.LocalAddress -eq "::") { "" }
        else { [string](Get-Process -Id $_.OwningProcess).Path }
    })
} catch { $result.listeners = $null }

function Read-Firewall {
    $policy = Get-NetFirewallProfile -PolicyStore ActiveStore -Name $result.network.profile
    if ($policy.Enabled -ne "True" -or $policy.DefaultInboundAction -ne "Block" -or
        $policy.AllowInboundRules -notin "True", "False" -or $policy.AllowLocalFirewallRules -notin "True", "False") { throw "Firewall state unknown" }
    $result.restricted = ($policy.AllowInboundRules -eq "False" -or $policy.AllowLocalFirewallRules -eq "False")
    $rules = @{}
    $result.labels = 0
    foreach ($rule in Get-NetFirewallRule -PolicyStore ActiveStore) {
        if ($label -and ($rule.DisplayName -eq $label -or $rule.Name -eq $label)) { $result.labels++ }
        if ($rule.Direction -eq "Inbound" -and $rule.Enabled -eq "True") {
            if ($rules.ContainsKey($rule.InstanceID)) { throw "Duplicate filter" }
            $rules[$rule.InstanceID] = $rule
        }
    }
    foreach ($app in Get-NetFirewallApplicationFilter -PolicyStore ActiveStore) {
        $rule = $rules[$app.InstanceID]
        $rules.Remove($app.InstanceID)
        if (!$rule -or $app.Package -or ($rule.Owner -and $app.Program -eq "Any")) { continue }
        $program = [string]$app.Program
        if ($program.StartsWith("\\?\") -and $program.Substring(4) -match "^[A-Za-z]:\\") {
            $program = $program.Substring(4)
        }
        if (!$program -or $program -match "[?*]") { throw "Unknown application filter" }
        if ($program -ne "Any" -and $program -notlike "*\screen-bridge-host.exe") { continue }
        $ports = $rule | Get-NetFirewallPortFilter
        if (!$ports.Protocol) { throw "Missing protocol" }
        if ($ports.Protocol -notin "TCP", "6", "Any") { continue }
        $localPorts = [string[]]$ports.LocalPort
        if ($localPorts.Count -eq 1 -and $localPorts[0] -match "^\d+$" -and [int]$localPorts[0] -ne $port) { continue }
        $service = ($rule | Get-NetFirewallServiceFilter).Service
        if (!$service) { throw "Missing service filter" }
        if ($service -ne "Any") { continue }
        $addresses = $rule | Get-NetFirewallAddressFilter
        $security = $rule | Get-NetFirewallSecurityFilter
        $limited = ($rule.Owner -or $rule.PolicyAppId -or $rule.PrimaryStatus -ne "OK" -or $rule.EnforcementStatus -notcontains "Enforced" -or
            $ports.RemotePort -notcontains "Any" -or ($rule | Get-NetFirewallInterfaceTypeFilter).InterfaceType -ne "Any" -or
            $security.Authentication -ne "NotRequired" -or $security.Encryption -ne "NotRequired" -or $security.LocalUser -ne "Any" -or
            $security.RemoteMachine -ne "Any" -or $security.RemoteUser -ne "Any")
        @{
            program = $program
            named = [bool]($label -and ($rule.DisplayName -eq $label -or $rule.Name -eq $label))
            profile = [string]$rule.Profile
            action = [string]$rule.Action
            protocol = [string]$ports.Protocol
            ports = [string[]]$ports.LocalPort
            interfaces = [string[]]($rule | Get-NetFirewallInterfaceFilter).InterfaceAlias
            local = [string[]]$addresses.LocalAddress
            remote = [string[]]$addresses.RemoteAddress
            limited = $limited
        }
    }
    if ($rules.Count) { throw "Missing application filter" }
}

if ($result.network) {
    try {
        $result.rules = @(Read-Firewall)
    } catch { $result.rules = $null }
}
if ($mode -eq "Access") {
    # Do not return an old profile after the slower rules query.
    $now = Read-Network
    if ($now.profile -ne "Private" -or !$now.id -or $now.id -cne $result.network.id -or
        $now.alias -cne $result.network.alias -or $now.prefix -ne $result.network.prefix) {
        $result.network = $null
    }
}
ConvertTo-Json -InputObject $result -Depth 6 -Compress
