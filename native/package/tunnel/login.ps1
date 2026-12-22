# asks for the nordvpn service login once and keeps it where only windows itself and administrators can read it
$file = Join-Path $PSScriptRoot 'login.txt'
Write-Host 'Copy both from nordaccount.com: NordVPN, then Manual setup, then Service credentials.'
Write-Host 'This is not your email and password.'
$name = (Read-Host 'Username').Trim()
$secret = Read-Host 'Password' -AsSecureString
$plain = [Net.NetworkCredential]::new('', $secret).Password.Trim()
if (-not $name -or -not $plain) { Write-Host 'Nothing was saved: both are needed.'; exit 1 }
# the file is closed off before the login goes into it
Set-Content -Path $file -Value '' -Encoding ascii
icacls $file /inheritance:r /grant '*S-1-5-18:R' '*S-1-5-32-544:F' | Out-Null
Set-Content -Path $file -Value $name, $plain -Encoding ascii
Write-Host 'Saved. You can close this window.'
