# Installs pp (promptpad) on Windows.
#   irm https://snyype.github.io/promptpad/install.ps1 | iex
# Installs to %USERPROFILE%\.promptpad\bin (override with PP_INSTALL_DIR) and adds it to your PATH.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$repo = 'snyype/promptpad'
$isArm = ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') -or ($env:PROCESSOR_ARCHITEW6432 -eq 'ARM64')
$arch = if ($isArm) { 'aarch64' } else { 'x86_64' }
$asset = "pp-$arch-pc-windows-msvc.zip"
$url = "https://github.com/$repo/releases/latest/download/$asset"
$dir = if ($env:PP_INSTALL_DIR) { $env:PP_INSTALL_DIR } else { Join-Path $env:USERPROFILE '.promptpad\bin' }
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("pp-install-" + [guid]::NewGuid())

New-Item -ItemType Directory -Force -Path $tmp, $dir | Out-Null
try {
    Write-Host "Downloading $asset"
    Invoke-WebRequest -Uri $url -OutFile (Join-Path $tmp $asset) -UseBasicParsing
    Invoke-WebRequest -Uri "$url.sha256" -OutFile (Join-Path $tmp "$asset.sha256") -UseBasicParsing

    $expected = (((Get-Content (Join-Path $tmp "$asset.sha256") -Raw).Trim() -split '\s+')[0]).TrimStart('*').ToLower()
    $actual = (Get-FileHash (Join-Path $tmp $asset) -Algorithm SHA256).Hash.ToLower()
    if ($expected -ne $actual) { throw "checksum mismatch, nothing was installed" }

    Expand-Archive -Path (Join-Path $tmp $asset) -DestinationPath $tmp -Force
    $target = Join-Path $dir 'pp.exe'
    $old = Join-Path $dir 'pp.old.exe'
    Remove-Item $old -Force -ErrorAction SilentlyContinue
    # A running pp.exe can't be overwritten, but it can be renamed out of the way.
    if (Test-Path $target) { Move-Item $target $old -Force }
    Copy-Item (Join-Path $tmp 'pp.exe') $target -Force
    Remove-Item $old -Force -ErrorAction SilentlyContinue

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not $userPath) { $userPath = '' }
    if (($userPath -split ';') -notcontains $dir) {
        [Environment]::SetEnvironmentVariable('Path', (($userPath.TrimEnd(';') + ';' + $dir).TrimStart(';')), 'User')
        $env:Path = "$env:Path;$dir"
        Write-Host "Added $dir to your PATH. New terminals will find pp."
    }
    Write-Host "Installed pp $(& $target --version) to $target"
    Write-Host "Start it with: pp"
}
catch {
    Write-Host "pp install: $($_.Exception.Message)" -ForegroundColor Red
}
finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
