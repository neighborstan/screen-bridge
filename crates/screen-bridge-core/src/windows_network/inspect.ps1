# Called by inspect_host with typed IPv4 and port. Never execute config text.
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$ip = $env:SCREENBRIDGE_CHECK_IP
$port = [int]$env:SCREENBRIDGE_CHECK_PORT
$result = @{}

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
    $policy = Get-NetFirewallProfile -PolicyStore ActiveStore -Name $profileName
    if ($policy.Enabled -ne "True") { throw "Firewall state unknown" }
    $result.restricted = ($policy.AllowInboundRules -eq "False" -or $policy.AllowLocalFirewallRules -eq "False")
    $rules = @{}
    Get-NetFirewallRule -PolicyStore ActiveStore -Direction Inbound -Enabled True |
        ForEach-Object { $rules[$_.InstanceID] = $_ }
    foreach ($app in Get-NetFirewallApplicationFilter -PolicyStore ActiveStore) {
        $rule = $rules[$app.InstanceID]
        if (!$rule -or $app.Package -or $rule.Owner -or $rule.PolicyAppId) { continue }
        if ($app.Program -ne "Any" -and $app.Program -notlike "*\screen-bridge-host.exe") { continue }
        $ports = $rule | Get-NetFirewallPortFilter
        if ($ports.Protocol -notin "TCP", "6", "Any") { continue }
        if (($rule | Get-NetFirewallServiceFilter).Service -ne "Any") { continue }
        $addresses = $rule | Get-NetFirewallAddressFilter
        $security = $rule | Get-NetFirewallSecurityFilter
        $limited = ($rule.PrimaryStatus -ne "OK" -or $rule.EnforcementStatus -notcontains "Enforced" -or
            $ports.RemotePort -notcontains "Any" -or ($rule | Get-NetFirewallInterfaceTypeFilter).InterfaceType -ne "Any" -or
            $security.Authentication -ne "NotRequired" -or $security.LocalUser -ne "Any" -or
            $security.RemoteMachine -ne "Any" -or $security.RemoteUser -ne "Any")
        @{
            program = [string]$app.Program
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
}

if ($ip -notlike "127.*") {
    try {
        $addresses = @(Get-NetIPAddress -IPAddress $ip -AddressFamily IPv4 -AddressState Preferred)
        if ($addresses.Count -eq 1) {
            $address = $addresses[0]
            $profiles = @(Get-NetConnectionProfile -InterfaceIndex $address.InterfaceIndex)
            if ($profiles.Count -eq 1 -and $profiles[0].IPv4Connectivity -ne "Disconnected") {
                $profileName = [string]$profiles[0].NetworkCategory
                if ($profileName -eq "DomainAuthenticated") { $profileName = "Domain" }
                $result.network = @{
                    alias = [string]$address.InterfaceAlias
                    prefix = [int]$address.PrefixLength
                    profile = $profileName
                }
                $result.rules = @(Read-Firewall)
            }
        }
    } catch { $result.rules = $null }
}
ConvertTo-Json -InputObject $result -Depth 6 -Compress
