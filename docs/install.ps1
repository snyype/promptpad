# Installs promptpad on Windows, as both `promptpad` and the short name `pp`.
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
    $target = Join-Path $dir 'promptpad.exe'
    foreach ($name in 'promptpad', 'pp') {
        $exe = Join-Path $dir "$name.exe"
        $old = Join-Path $dir "$name.old.exe"
        Remove-Item $old -Force -ErrorAction SilentlyContinue
        # A running .exe can't be overwritten, but it can be renamed out of the way.
        if (Test-Path $exe) { Move-Item $exe $old -Force }
        Copy-Item (Join-Path $tmp 'pp.exe') $exe -Force
        Remove-Item $old -Force -ErrorAction SilentlyContinue
    }

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not $userPath) { $userPath = '' }
    if (($userPath -split ';') -notcontains $dir) {
        [Environment]::SetEnvironmentVariable('Path', (($userPath.TrimEnd(';') + ';' + $dir).TrimStart(';')), 'User')
        $env:Path = "$env:Path;$dir"
        Write-Host "Added $dir to your PATH. New terminals will find promptpad."
    }
    # Windows Terminal asks before every multi-line paste, even into promptpad, where a
    # paste is only text and never sends. Turn that warning off, unless you already
    # chose a setting for it. PP_NO_TERMINAL_SETUP=1 skips this.
    if (-not $env:PP_NO_TERMINAL_SETUP) {
        $wt = @(
            "$env:LOCALAPPDATA\Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json",
            "$env:LOCALAPPDATA\Packages\Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe\LocalState\settings.json",
            "$env:LOCALAPPDATA\Microsoft\Windows Terminal\settings.json"
        )
        foreach ($f in $wt) {
            if (-not (Test-Path $f)) { continue }
            try {
                $raw = [IO.File]::ReadAllText($f)
                if ($raw -match '"(warning\.multiLinePaste|multiLinePasteWarning)"') { continue }
                $new = ([regex]'\{').Replace($raw, "{`r`n    `"warning.multiLinePaste`": false,", 1)
                Copy-Item $f "$f.before-promptpad" -Force
                [IO.File]::WriteAllText($f, $new, (New-Object Text.UTF8Encoding $false))
                Write-Host "Turned off Windows Terminal's multi-line paste warning (backup: $f.before-promptpad)."
                Write-Host "  It applies to every tab. Turn it back on in Terminal Settings > Interaction."
            } catch {
                Write-Host "Couldn't update $f, so pastes may still ask first: $($_.Exception.Message)"
            }
        }
    }

    Write-Host "Installed promptpad $(& $target --version) to $dir"
    Write-Host "Start it with: promptpad   (or the short name: pp)"
}
catch {
    Write-Host "promptpad install: $($_.Exception.Message)" -ForegroundColor Red
}
finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
