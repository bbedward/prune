# Installs Prune for this user on Windows, in PowerShell:
#
#   irm https://prune.eat/install.ps1 | iex
#
# Prune goes to %LOCALAPPDATA%\Programs\Prune, with a Start Menu shortcut, and is listed in
# Settings > Apps, where it can be uninstalled. It updates itself from then on.
#
# PRUNE_DOWNLOAD_URL downloads Prune from another place than the latest release.
# PRUNE_INSTALL_DENO=1 installs Deno without asking when there is no JavaScript runtime, and
# PRUNE_INSTALL_DENO=0 never does. PRUNE_NO_OPEN=1 doesn't open Prune once it is installed.

# Run with iex, so it never calls exit, which would close the reader's PowerShell.
function Install-Prune {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $downloadUrl = if ($env:PRUNE_DOWNLOAD_URL) { $env:PRUNE_DOWNLOAD_URL } else { 'https://github.com/bbedward/prune/releases/latest/download' }
    $dir = Join-Path $env:LOCALAPPDATA 'Programs\Prune'
    $exe = Join-Path $dir 'prune.exe'
    $shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Prune.lnk'
    $uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Prune'

    # A 32-bit PowerShell on a 64-bit Windows says x86 in PROCESSOR_ARCHITECTURE.
    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    switch ($arch) {
        'AMD64' { $asset = 'Prune-windows-x86_64.zip' }
        # Windows on ARM runs the x86_64 build, emulated, until there is one of its own.
        'ARM64' { $asset = 'Prune-windows-x86_64.zip'; Write-Host 'This is an ARM PC: Prune runs here emulated.' }
        default { Write-Error "Prune runs on 64-bit Windows; this is $arch."; return }
    }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("prune-" + [Guid]::NewGuid())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Write-Host 'Downloading Prune...'
        $zip = Join-Path $tmp 'prune.zip'
        Invoke-WebRequest -UseBasicParsing -Uri "$downloadUrl/$asset" -OutFile $zip
        Expand-Archive -Path $zip -DestinationPath (Join-Path $tmp 'unzipped') -Force
        $fresh = Join-Path $tmp 'unzipped\prune.exe'
        if (-not (Test-Path $fresh)) { Write-Error "The download isn't a copy of Prune."; return }

        $running = Get-Process -Name prune -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }
        if ($running) {
            Write-Host 'Quitting Prune...'
            $running | ForEach-Object { $_.CloseMainWindow() | Out-Null }
            Start-Sleep -Seconds 2
            $running | Where-Object { -not $_.HasExited } | Stop-Process -Force
        }

        New-Item -ItemType Directory -Path $dir -Force | Out-Null
        # Moved aside rather than overwritten, so a copy that is still running can't stop it.
        if (Test-Path $exe) {
            Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue
            Move-Item $exe "$exe.old" -Force
        }
        Move-Item $fresh $exe -Force
        Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue
    }
    finally {
        Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }

    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($shortcut)
    $link.TargetPath = $exe
    $link.WorkingDirectory = $dir
    $link.IconLocation = "$exe,0"
    $link.Description = 'YouTube Music as a real app'
    $link.Save()

    $uninstaller = Join-Path $dir 'uninstall.ps1'
    Set-Content -Path $uninstaller -Encoding UTF8 -Value @"
# Removes Prune, its shortcut and its entry in Settings > Apps. Your settings stay.
Get-Process -Name prune -ErrorAction SilentlyContinue | Where-Object { `$_.Path -eq '$exe' } | Stop-Process -Force
Start-Sleep -Seconds 1
Remove-Item '$shortcut' -Force -ErrorAction SilentlyContinue
Remove-Item '$uninstallKey' -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item '$dir' -Recurse -Force -ErrorAction SilentlyContinue
"@

    $version = (Get-Item $exe).VersionInfo.ProductVersion
    New-Item -Path $uninstallKey -Force | Out-Null
    $values = @{
        DisplayName     = 'Prune'
        DisplayIcon     = "$exe,0"
        DisplayVersion  = "$version"
        Publisher       = 'Prune'
        InstallLocation = $dir
        URLInfoAbout    = 'https://prune.eat'
        UninstallString = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$uninstaller`""
    }
    foreach ($name in $values.Keys) {
        New-ItemProperty -Path $uninstallKey -Name $name -Value $values[$name] -PropertyType String -Force | Out-Null
    }
    foreach ($name in 'NoModify', 'NoRepair') {
        New-ItemProperty -Path $uninstallKey -Name $name -Value 1 -PropertyType DWord -Force | Out-Null
    }
    $size = [int]((Get-Item $exe).Length / 1KB)
    New-ItemProperty -Path $uninstallKey -Name EstimatedSize -Value $size -PropertyType DWord -Force | Out-Null

    Install-JsRuntime

    Write-Host ''
    Write-Host "Prune is installed in $dir. Open it from the Start menu. It updates itself."
    if ($env:PRUNE_NO_OPEN -ne '1') {
        Start-Process -FilePath $exe -WorkingDirectory $dir
    }
}

# yt-dlp, which Prune downloads itself, needs a JavaScript runtime to read YouTube's pages. Prune
# looks for one on the PATH and in ~\.deno\bin and ~\.bun\bin.
function Install-JsRuntime {
    foreach ($name in 'deno', 'bun', 'node', 'qjs') {
        if (Get-Command $name -ErrorAction SilentlyContinue) { return }
    }
    foreach ($path in "$HOME\.deno\bin\deno.exe", "$HOME\.bun\bin\bun.exe") {
        if (Test-Path $path) { return }
    }
    Write-Host ''
    Write-Host 'Prune plays music through yt-dlp, which needs a JavaScript runtime: Deno, Node, Bun or QuickJS. None was found.'
    $later = 'Install one before you play anything, for example Deno: irm https://deno.land/install.ps1 | iex'
    switch ($env:PRUNE_INSTALL_DENO) {
        '1' { }
        '0' { Write-Host $later; return }
        default {
            $answer = Read-Host 'Install Deno into ~\.deno with its official installer? [Y/n]'
            if ($answer -and $answer -notmatch '^(y|yes)$') { Write-Host $later; return }
        }
    }
    try {
        Write-Host 'Installing Deno...'
        Invoke-RestMethod -UseBasicParsing https://deno.land/install.ps1 | Invoke-Expression
        Write-Host 'Deno is installed in ~\.deno.'
    }
    catch {
        Write-Host "Deno's installer failed: $_"
        Write-Host $later
    }
}

Install-Prune
