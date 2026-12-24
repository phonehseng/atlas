# builds the finished atlas: dist\Atlas (runs from anywhere) and dist\Atlas-Setup.exe (the installer)
#   powershell -ExecutionPolicy Bypass -File native\package\build.ps1
# needs rust (gnu toolchain), go, windres, 7-zip and inno setup 6
$ErrorActionPreference = 'Stop'
$native = Split-Path $PSScriptRoot
$dist = Join-Path (Split-Path $native) 'dist'
$app = Join-Path $dist 'Atlas'
$tools = Join-Path $native 'target\package'

# the video player, for every 64-bit processor. a newer one needs its address and checksum changed together
$player = @{
    Url  = 'https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261210/mpv-dev-x86_64-20261210-git-afd386480c.7z'
    Hash = '9f7cb0c52e4e1297aa5ab2e33fe59273b81646a8d93b9361042d8d4c875d3af5'
}

function Find-Program([string[]]$places) {
    $found = $places | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $found) { throw "missing: $($places[0])" }
    $found
}
$7z = Find-Program 'C:\Program Files\7-Zip\7z.exe', 'C:\Program Files (x86)\7-Zip\7z.exe'
$inno = Find-Program "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe'

New-Item -ItemType Directory -Force $tools | Out-Null
$archive = Join-Path $tools "player-$($player.Hash.Substring(0, 12)).7z"
if (-not (Test-Path $archive)) {
    $ProgressPreference = 'SilentlyContinue'  # the progress bar makes the download many times slower
    Invoke-WebRequest $player.Url -OutFile "$archive.part" -UseBasicParsing
    Move-Item -Force "$archive.part" $archive
}
if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $player.Hash) {
    Remove-Item $archive
    throw 'the video player is not the file it should be'
}

Push-Location $native
try {
    cargo build --release --quiet
    if ($LASTEXITCODE) { throw 'atlas did not compile' }
} finally { Pop-Location }

if (Test-Path $app) { Remove-Item -Recurse -Force $app }
New-Item -ItemType Directory -Force $app | Out-Null
Copy-Item "$native\target\release\atlas.exe" "$app\Atlas.exe"
& $7z e $archive "-o$app" 'libmpv-2.dll' -y | Out-Null
if (-not (Test-Path "$app\libmpv-2.dll")) { throw 'the video player is missing from its archive' }
# the setup for the download programs, for a pc that has none yet
$go = if (Test-Path 'D:\Videos\Tools\go\bin\go.exe') { 'D:\Videos\Tools\go\bin\go.exe' } else { 'go' }
$env:GOOS = 'windows'; $env:GOARCH = 'amd64'; $env:CGO_ENABLED = '0'
& $go build -C (Split-Path $native) -trimpath -ldflags '-s -w -H windowsgui' -o "$app\MediaStackSetup.exe" .
if ($LASTEXITCODE) { throw 'the setup for the download programs did not compile' }
Copy-Item -Recurse "$native\assets\anime4k" "$app\anime4k"
Copy-Item (Join-Path (Split-Path $native) 'LICENSE'), "$PSScriptRoot\CREDITS.txt" $app

$version = (Select-String -Path "$native\Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
& $inno /Qp "/DVersion=$version" "/DSource=$app" "/DOut=$dist" "$PSScriptRoot\atlas.iss"
if ($LASTEXITCODE) { throw 'the installer was not built' }
Get-Item "$app\Atlas.exe", "$app\libmpv-2.dll", "$dist\Atlas-Setup.exe" | ForEach-Object {
    '{0,-24} {1,7:N1} MB  {2}' -f $_.Name, ($_.Length / 1MB), (Get-FileHash $_ -Algorithm SHA256).Hash.ToLower()
}
