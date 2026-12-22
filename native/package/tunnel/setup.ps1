# gives atlas a vpn tunnel of its own, which nothing uses unless it is tied to it: windows keeps its connection and its name
# lookups. atlas runs this once as administrator, with a connection file from any vpn (openvpn or wireguard) or for nordvpn
# without one. the last line of result.txt in -Work is a sentence for the person, or "ok"
param(
    [Parameter(Mandatory)][string]$Work,
    [Parameter(Mandatory)][string]$User,
    [string]$Name = 'VPN',
    [string]$File,
    [switch]$Nord,
    # for tests: leaves the tunnel that is set up now alone and only writes the cleaned file to -Work
    [switch]$OnlyRead
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = 'Tls12'
$adapter = 'Atlas VPN'
$service = 'AtlasVPN'
$place = Join-Path $env:ProgramFiles 'Atlas VPN'
$openvpn = Join-Path $env:ProgramFiles 'OpenVPN\bin'
$wireguard = Join-Path $env:ProgramFiles 'WireGuard'
$tasks = '\Media Server\'
# where the very first ones were set up, only with nordvpn
$first = Join-Path $env:ProgramFiles 'OpenVPN\atlas'

# only these lines are taken from a file. openvpn files can name programs to run, and this one runs as windows itself
$known = 'remote', 'proto', 'port', 'cipher', 'data-ciphers', 'data-ciphers-fallback', 'ncp-ciphers', 'auth', 'remote-cert-tls', 'verify-x509-name',
    'key-direction', 'tls-version-min', 'tls-cipher', 'tls-ciphersuites', 'tls-groups', 'reneg-sec', 'tun-mtu', 'mssfix', 'comp-lzo', 'compress',
    'allow-compression', 'remote-random', 'float', 'explicit-exit-notify'
$blocks = 'ca', 'cert', 'key', 'tls-auth', 'tls-crypt', 'tls-crypt-v2', 'extra-certs'

function Read-OpenVpn([string[]]$lines) {
    $kept = [Collections.Generic.List[string]]::new()
    $login = $false; $inside = $null; $seen = @()
    foreach ($line in $lines) {
        $line = $line.Trim()
        if ($inside) {
            if ($line -eq "</$inside>") { if ($blocks -contains $inside) { $kept.Add($line) }; $inside = $null }
            # openvpn ends a block sooner than this does when something follows its end, so nothing like that gets in
            elseif ($blocks -contains $inside -and $line -notmatch '^<') { $kept.Add($line) }
            continue
        }
        if ($line -match '^<([a-z0-9-]+)>$') { $inside = $Matches[1]; $seen += $inside; if ($blocks -contains $inside) { $kept.Add($line) }; continue }
        $word = ($line -split '\s+')[0]
        if ($word -eq 'auth-user-pass') { $login = $true }
        elseif ($known -contains $word) { $kept.Add($line); $seen += $word }
        elseif ($blocks -contains $word) { throw 'This file needs other files next to it. Get the version of it that has everything in one file.' }
    }
    if ($seen -notcontains 'remote' -or $seen -notcontains 'ca') { throw 'This is not a complete VPN connection file.' }
    $own = @(
        'client', 'dev tun', "dev-node `"$adapter`"", 'disable-dco', 'nobind', 'persist-key', 'persist-tun', 'resolv-retry infinite'
        'ping 15', 'ping-restart 60', 'auth-nocache', 'auth-retry none', 'script-security 1', 'verb 3'
        'route-nopull', 'pull-filter ignore "redirect-gateway"', 'pull-filter ignore "dhcp-option"', 'pull-filter ignore "dns"'
        'pull-filter ignore "block-outside-dns"', 'pull-filter ignore "ifconfig-ipv6"', 'pull-filter ignore "route-ipv6"'
        'route 0.0.0.0 0.0.0.0 vpn_gateway 9000' # last in line, only for what is tied to this adapter
    )
    if ($login) { $own += 'auth-user-pass login.txt' }
    @{ Kind = 'openvpn'; Login = $login; Text = $own + $kept }
}

function Read-WireGuard([string[]]$lines) {
    $part = ''; $peers = 0; $got = @{}
    foreach ($line in $lines) {
        $line = ($line -replace '[#;].*$').Trim()
        if ($line -match '^\[(\w+)\]$') { $part = $Matches[1].ToLower(); if ($part -eq 'peer') { $peers++ }; continue }
        if ($line -notmatch '^(\w+)\s*=\s*(.+)$') { continue }
        if ($part -eq 'peer' -and $peers -gt 1) { continue }
        $key = "$part.$($Matches[1].ToLower())"
        $got[$key] = if ($got[$key]) { "$($got[$key]),$($Matches[2].Trim())" } else { $Matches[2].Trim() }
    }
    $own = @("$($got['interface.address'])" -split ',' | ForEach-Object { $_.Trim() } | Where-Object { $_ -match '^\d+(\.\d+){3}(/\d+)?$' })
    if (-not ($got['interface.privatekey'] -and $got['peer.publickey'] -and $got['peer.endpoint'] -and $own)) { throw 'This is not a complete VPN connection file.' }
    $text = @('[Interface]', "PrivateKey = $($got['interface.privatekey'])", "Address = $($own[0])", 'Table = off')
    if ($got['interface.mtu'] -match '^\d+$') { $text += "MTU = $($got['interface.mtu'])" }
    $text += '', '[Peer]', "PublicKey = $($got['peer.publickey'])"
    if ($got['peer.presharedkey']) { $text += "PresharedKey = $($got['peer.presharedkey'])" }
    $text += 'AllowedIPs = 0.0.0.0/0', "Endpoint = $($got['peer.endpoint'])", 'PersistentKeepalive = 25'
    @{ Kind = 'wireguard'; Login = $false; Text = $text }
}

# nordvpn hands its files to anyone. the servers it recommends are near this pc
function Get-Nord {
    $ask = 'https://api.nordvpn.com/v1/servers/recommendations?filters[servers_technologies][identifier]=openvpn_udp&filters[servers_groups][identifier]=legacy_p2p&limit=3'
    $servers = Invoke-RestMethod $ask -UseBasicParsing
    $servers = @($servers | ForEach-Object { $_ }) # it comes as one list inside another
    $text = (Invoke-WebRequest "https://downloads.nordcdn.com/configs/files/ovpn_udp/servers/$($servers[0].hostname).udp.ovpn" -UseBasicParsing).Content
    if ($text -is [byte[]]) { $text = [Text.Encoding]::UTF8.GetString($text) }
    # the name belongs to one server, and nordvpn's own certificate authority vouches for all of them
    $lines = $text -split "`r?`n" | Where-Object { $_ -notmatch '^\s*(remote|verify-x509-name)\s' }
    $servers.station | Where-Object { $_ -match '^\d+(\.\d+){3}$' } | ForEach-Object { "remote $_ 1194" }
    'remote-random'
    $lines
}

function Install-Program([string]$id, [string]$test, [string]$site, [string[]]$more) {
    if (Test-Path $test) { return }
    if (Get-Command winget -ErrorAction SilentlyContinue) {
        winget install --id $id --exact --silent --accept-source-agreements --accept-package-agreements --disable-interactivity @more | Out-Null
    }
    if (-not (Test-Path $test)) { throw "Install the free program from $site first, then try again." }
}

# only windows itself and administrators read what is in here: it has keys and logins
function Protect([string]$path) { icacls $path /inheritance:r /grant '*S-1-5-18:R' '*S-1-5-32-544:F' | Out-Null }

function Write-Private([string]$path, [string[]]$lines) {
    Set-Content $path '' -Encoding ascii
    Protect $path
    Set-Content $path $lines -Encoding ascii
}

function Save-Login([string]$why) {
    $about = if ($Nord) { 'The service credentials from your Nord Account: NordVPN, then Manual setup. Not your email.' } else { "The user name and password $Name gives you for OpenVPN. Often not the ones for its website." }
    $given = $Host.UI.PromptForCredential("$Name for Atlas", "$why$about", '', '')
    if (-not $given -or -not $given.GetNetworkCredential().Password) { throw 'Nothing was changed.' }
    Write-Private (Join-Path $place 'login.txt') $given.UserName.TrimStart('\'), $given.GetNetworkCredential().Password
}

function Add-Task([string]$name, [string]$program, [string]$arguments, [string]$from = $place) {
    $action = New-ScheduledTaskAction -Execute $program -Argument $arguments -WorkingDirectory $from
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit 0 -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew
    $who = New-ScheduledTaskPrincipal -UserId 'S-1-5-18' -RunLevel Highest
    Register-ScheduledTask -TaskPath $tasks.TrimEnd('\') -TaskName $name -Action $action -Settings $settings -Principal $who -Description 'The VPN tunnel only downloads use. Atlas opens and closes it.' -Force | Out-Null
    # this person may start and stop it without being asked for permission each time
    $schedule = New-Object -ComObject Schedule.Service; $schedule.Connect()
    $schedule.GetFolder($tasks.TrimEnd('\')).GetTask($name).SetSecurityDescriptor("D:(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGX;;;$User)", 0)
}

function Close-Tunnel {
    foreach ($task in Get-ScheduledTask -TaskPath $tasks -TaskName $adapter -ErrorAction SilentlyContinue) { Stop-ScheduledTask -InputObject $task }
    if (Get-Service "WireGuardTunnel`$$service" -ErrorAction SilentlyContinue) { & "$wireguard\wireguard.exe" /uninstalltunnelservice $service | Out-Null }
    Start-Sleep 2
}

function Add-Adapter {
    if (-not (Get-NetAdapter -Name $adapter -ErrorAction SilentlyContinue)) { & "$openvpn\tapctl.exe" create --name $adapter --hwid 'root\tap0901' | Out-Null }
}

# the vpn that worked before works again
function Restore-Before([string]$before) {
    Remove-Item $place -Recurse -Force
    if (Test-Path $before) {
        New-Item -ItemType Directory $place | Out-Null
        foreach ($one in Get-ChildItem $before -File) {
            $back = Join-Path $place $one.Name
            if ($one.Name -match '^login\.txt$|\.ovpn$|\.conf$') { Write-Private $back (Get-Content $one.FullName) } else { Copy-Item $one.FullName $back }
        }
        if (@(Get-Content (Join-Path $place 'ready.txt') -ErrorAction SilentlyContinue)[1] -eq 'openvpn') {
            Add-Adapter
            Add-Task $adapter "$openvpn\openvpn.exe" '--config tunnel.ovpn --log tunnel.log'
        }
    } elseif (Test-Path (Join-Path $first 'login.txt')) {
        Add-Adapter
        Add-Task $adapter "$openvpn\openvpn.exe" '--config atlas-vpn.ovpn --log tunnel.log' $first
    }
}

function Add-OpenVpn($made) {
    Install-Program 'OpenVPNTechnologies.OpenVPN' "$openvpn\openvpn.exe" 'openvpn.net' '--custom', 'ADDLOCAL=OpenVPN,Drivers,Drivers.TAPWindows6 SELECT_OPENVPNGUI=0'
    Add-Adapter
    Set-NetIPInterface -InterfaceAlias $adapter -AddressFamily IPv4 -AutomaticMetric Disabled -InterfaceMetric 9000
    Disable-NetAdapterBinding -Name $adapter -ComponentID ms_tcpip6 -ErrorAction SilentlyContinue
    Write-Private (Join-Path $place 'tunnel.ovpn') $made.Text
    Add-Task $adapter "$openvpn\openvpn.exe" '--config tunnel.ovpn --log tunnel.log'
    $login = Join-Path $place 'login.txt'
    # the login from before is tried first, so changing servers doesn't ask for it again
    $older = Join-Path $first 'login.txt'
    if ($Nord -and (Test-Path $older) -and -not (Test-Path $login)) { Write-Private $login (Get-Content $older) }
    $why = ''
    for ($try = 0; $try -lt 4; $try++) {
        if ($made.Login -and ($why -or -not (Test-Path $login))) { Save-Login $why }
        $log = Join-Path $place 'tunnel.log'
        Remove-Item $log -ErrorAction SilentlyContinue
        Start-ScheduledTask -TaskPath $tasks -TaskName $adapter
        $since = Get-Date; $said = ''
        while (((Get-Date) - $since).TotalSeconds -lt 40 -and $said -notmatch 'Initialization Sequence Completed|AUTH_FAILED|process exiting|Exiting due') {
            Start-Sleep -Milliseconds 500
            $said = "$(Get-Content $log -Raw -ErrorAction SilentlyContinue)"
        }
        Close-Tunnel
        if ($said -match 'Initialization Sequence Completed') { return }
        if ($said -notmatch 'AUTH_FAILED') { throw "$Name didn't answer. Try another server's file." }
        $why = "That login wasn't accepted. "
    }
    throw "The login wasn't accepted."
}

function Add-WireGuard($made) {
    Install-Program 'WireGuard.WireGuard' "$wireguard\wireguard.exe" 'wireguard.com/install' @()
    # two adapters can't have the same name
    if (Get-NetAdapter -Name $adapter -ErrorAction SilentlyContinue) { & "$openvpn\tapctl.exe" delete $adapter | Out-Null }
    Write-Private (Join-Path $place "$service.conf") $made.Text
    Set-Content (Join-Path $place 'open.ps1') -Encoding ascii -Value @"
# opens the tunnel. it only gets the name atlas looks for once the other side has answered
`$ErrorActionPreference = 'Stop'
& '$wireguard\wireguard.exe' /installtunnelservice "`$PSScriptRoot\$service.conf"
for (`$i = 0; `$i -lt 40; `$i++) {
    Start-Sleep -Milliseconds 500
    `$answered = (& '$wireguard\wg.exe' show $service latest-handshakes 2>`$null) -match '\t[1-9]\d*'
    if (`$answered) {
        Set-NetIPInterface -InterfaceAlias $service -AddressFamily IPv4 -AutomaticMetric Disabled -InterfaceMetric 9000
        New-NetRoute -InterfaceAlias $service -DestinationPrefix '0.0.0.0/0' -NextHop '0.0.0.0' -RouteMetric 9000 -PolicyStore ActiveStore | Out-Null
        Rename-NetAdapter -Name $service -NewName '$adapter'
        exit 0
    }
}
& '$wireguard\wireguard.exe' /uninstalltunnelservice $service
exit 1
"@
    $shell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    Add-Task $adapter $shell "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$place\open.ps1`""
    Add-Task "$adapter off" "$wireguard\wireguard.exe" "/uninstalltunnelservice $service"
    Start-ScheduledTask -TaskPath $tasks -TaskName $adapter
    $since = Get-Date
    do { Start-Sleep -Milliseconds 500; $up = Get-NetAdapter -Name $adapter -ErrorAction SilentlyContinue } until ($up -or ((Get-Date) - $since).TotalSeconds -gt 35)
    Close-Tunnel
    if (-not $up) { throw "$Name didn't answer. Try another server's file." }
}

$result = 'Something went wrong. Nothing else on this PC was changed.'
try {
    $lines = if ($Nord) { Get-Nord } else { Get-Content -LiteralPath $File -TotalCount 5000 }
    $made = if (@($lines) -match '^\s*\[Interface\]\s*$') { Read-WireGuard $lines } else { Read-OpenVpn $lines }
    if ($OnlyRead) {
        Set-Content (Join-Path $Work 'cleaned.txt') $made.Text -Encoding ascii
    } else {
        Close-Tunnel
        # everything as it was, for when the new one doesn't work
        $before = Join-Path $env:ProgramFiles 'Atlas VPN before'
        if (Test-Path $before) { Remove-Item $before -Recurse -Force }
        if (Test-Path $place) {
            New-Item -ItemType Directory $before | Out-Null
            icacls $before /inheritance:r /grant '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' | Out-Null
            Get-ChildItem $place -File | Copy-Item -Destination $before
        }
        New-Item -ItemType Directory -Force $place | Out-Null
        $ready = Join-Path $place 'ready.txt'
        try {
            # another vpn's login is of no use to this one
            if ((Test-Path $ready) -and @(Get-Content $ready)[0] -ne $Name) { Remove-Item (Join-Path $place 'login.txt') -ErrorAction SilentlyContinue }
            if ($made.Kind -eq 'wireguard') { Add-WireGuard $made } else { Add-OpenVpn $made }
            Set-Content $ready $Name, $made.Kind -Encoding ascii
        } catch {
            Close-Tunnel
            Restore-Before $before
            throw
        } finally { if (Test-Path $before) { Remove-Item $before -Recurse -Force } }
    }
    $result = 'ok'
} catch {
    $_ | Out-String | Set-Content (Join-Path $Work 'details.txt') -Encoding utf8
    # the sentences above are for the person, anything else is for the log
    if ($_.Exception -is [Management.Automation.RuntimeException] -and $_.CategoryInfo.Category -eq 'OperationStopped') { $result = "$($_.Exception.Message)" }
    elseif ($_.Exception -is [Net.WebException]) { $result = "$Name's site didn't answer. Try again in a moment." }
}
Set-Content (Join-Path $Work 'result.txt') $result -Encoding utf8
