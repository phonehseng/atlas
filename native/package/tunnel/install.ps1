# sets up the adapter, the files and the task that starts the tunnel. run once as administrator
param([string]$From, [string]$User)
$ErrorActionPreference = 'Stop'
Start-Transcript -Path (Join-Path $From 'install.log') -Force | Out-Null
try {
    $bin = 'C:\Program Files\OpenVPN\bin'
    $home_ = 'C:\Program Files\OpenVPN\atlas'
    New-Item -ItemType Directory -Force $home_ | Out-Null
    Copy-Item (Join-Path $From 'atlas-vpn.ovpn'), (Join-Path $From 'login.ps1') $home_ -Force
    if (-not (Get-NetAdapter -Name 'Atlas VPN' -ErrorAction SilentlyContinue)) {
        & "$bin\tapctl.exe" create --name 'Atlas VPN' --hwid 'root\tap0901'
    }
    # it never offers windows a name server, and comes last when windows picks a way out
    Set-NetIPInterface -InterfaceAlias 'Atlas VPN' -AddressFamily IPv4 -AutomaticMetric Disabled -InterfaceMetric 9000
    Disable-NetAdapterBinding -Name 'Atlas VPN' -ComponentID ms_tcpip6 -ErrorAction SilentlyContinue
    $action = New-ScheduledTaskAction -Execute "$bin\openvpn.exe" -Argument '--config atlas-vpn.ovpn --log tunnel.log' -WorkingDirectory $home_
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit 0 -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew
    $who = New-ScheduledTaskPrincipal -UserId 'S-1-5-18' -RunLevel Highest
    Register-ScheduledTask -TaskPath '\Media Server' -TaskName 'Atlas VPN' -Action $action -Settings $settings -Principal $who -Description 'The VPN tunnel only qBittorrent uses. Atlas starts and stops it.' -Force | Out-Null
    # this person may start and stop it without being asked for permission each time
    $service = New-Object -ComObject Schedule.Service; $service.Connect()
    $service.GetFolder('\Media Server').GetTask('Atlas VPN').SetSecurityDescriptor("D:(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGX;;;$User)", 0)
    'finished'
} catch { "failed: $_" } finally { Stop-Transcript | Out-Null }
