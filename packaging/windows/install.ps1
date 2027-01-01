# Renver installer for Windows.
#
#   irm https://raw.githubusercontent.com/zParik/Renver/main/packaging/windows/install.ps1 | iex
#
# It downloads a release from GitHub, checks it against the SHA-256 published
# with that release, and puts it into %LOCALAPPDATA%\Programs\Renver. It adds a
# Start menu entry, an entry under Settings > Apps, and "Edit with Renver"
# in the right-click menu of videos. It asks whether Renver starts with Windows,
# and whether to install Renver Clips, an app to look through your clips.
# All of it is for your user only, so it needs no administrator. Run it again to
# update. Uninstall under Settings > Apps; your clips and settings stay.
#
# With options:
#
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/zParik/Renver/main/packaging/windows/install.ps1))) -NoContextMenu
#
# This file is plain ASCII, because Windows PowerShell reads a file without a
# byte order mark in the old code page of the system.

param(
    # The release to install, for example 0.2.7-alpha. Default: the newest one for Windows.
    [string]$Version,
    # Install this ZIP of a release and download nothing.
    [string]$Zip,
    # Start Renver with Windows, or do not, without asking.
    [switch]$Autostart,
    [switch]$NoAutostart,
    # Leave "Edit with Renver" out of the right-click menu.
    [switch]$NoContextMenu,
    # Install Renver Clips too, or do not, without asking.
    [switch]$Clips,
    [switch]$NoClips,
    # Do not start Renver at the end.
    [switch]$NoStart,
    # Remove Renver.
    [switch]$Uninstall
)

function Invoke-RenverSetup {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'

    $repo = 'zParik/Renver'
    $programs = Join-Path $env:LOCALAPPDATA 'Programs'
    $folder = Join-Path $programs 'Renver'
    $exe = Join-Path $folder 'renver.exe'
    $staging = Join-Path $programs 'Renver.new'
    $shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Renver.lnk'
    $run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    $entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Renver'
    $menu = 'HKCU:\Software\Classes\SystemFileAssociations\.mp4\shell\Renver'
    $clipsExe = Join-Path $programs 'Renver Clips\renver-clips.exe'
    # What a release puts into the folder. Nothing else in there is touched.
    $ours = 'renver.exe', 'ffmpeg.exe', 'ffprobe.exe', 'av*.dll', 'sw*.dll', 'install.ps1', 'uninstall.exe', 'LICENSE.txt', 'licenses'

    # --- Output --------------------------------------------------------------

    $terminal = -not [Console]::IsOutputRedirected
    $colour = $terminal -and -not $env:NO_COLOR -and $Host.UI.SupportsVirtualTerminal
    $esc = [string][char]27
    function Paint($code, $text) { if ($colour) { "$esc[${code}m$text$esc[0m" } else { "$text" } }
    function Pink($text) { Paint '38;2;255;45;138' $text }
    function Grey($text) { Paint '38;2;150;150;158' $text }
    # The colour of part $i of $n, from pale pink to the hot pink of Renver.
    function Tint($i, $n) {
        $share = if ($n -gt 1) { $i / ($n - 1) } else { 1 }
        '38;2;255;{0};{1}' -f [int](194 - 149 * $share), [int](221 - 83 * $share)
    }
    function Bar($filled, $width) {
        $full = if ($colour) { [string][char]0x2501 } else { '#' }
        $empty = if ($colour) { $full } else { '-' }
        $out = ''
        for ($i = 0; $i -lt $width; $i++) {
            $out += if ($i -lt $filled) { Paint (Tint $i $width) $full } else { Paint '38;2;68;68;74' $empty }
        }
        $out
    }
    function Say($text) { Write-Host $text }
    function Ok($text) { Say "    $(Pink ([string][char]0x221A)) $text" }
    function Note($text) { Say "      $(Grey $text)" }
    function Step($number, $total, $name) {
        Say ''
        Say "  $(Paint '1;38;2;5;5;5;48;2;255;45;138' " $($name.PadRight(9))") $(Bar ($number * 6) ($total * 6)) $(Grey "$number/$total")"
    }
    function Banner {
        $rows = @(
            '######7 #######7###7   ##7##7   ##7#######7######7'
            '##F==##7##F====J####7  ##|##|   ##|##F====J##F==##7'
            '######FJ#####7  ##F##7 ##|##|   ##|#####7  ######FJ'
            '##F==##7##F==J  ##|L##7##|L##7 ##FJ##F==J  ##F==##7'
            '##|  ##|#######7##| L####| L####FJ #######7##|  ##|'
            'L=J  L=JL======JL=J  L===J  L===J  L======JL=J  L=J'
        )
        $glyphs = @{ '#' = 0x2588; '7' = 0x2557; 'F' = 0x2554; '=' = 0x2550; '|' = 0x2551; 'J' = 0x255D; 'L' = 0x255A }
        Say ''
        if ($colour -and $Host.UI.RawUI.WindowSize.Width -ge 56) {
            for ($i = 0; $i -lt $rows.Count; $i++) {
                $row = -join ($rows[$i].ToCharArray() | ForEach-Object {
                        if ($glyphs.ContainsKey([string]$_)) { [char]$glyphs[[string]$_] } else { $_ }
                    })
                Say "  $(Paint (Tint $i $rows.Count) $row)"
            }
        } else {
            Say "  $(Pink 'RENVER')"
        }
        Say "  $(Grey 'Instant replay for gamers, on Windows')"
    }

    # --- Parts ---------------------------------------------------------------

    $asks = [Environment]::UserInteractive -and $terminal -and -not [Console]::IsInputRedirected

    function Has-Value($key, $name) { $null -ne (Get-ItemProperty $key -Name $name -ErrorAction SilentlyContinue) }

    # Ends the Renver of this folder. Returns whether one was running.
    function Stop-Renver {
        $running = @(Get-Process renver -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe })
        foreach ($process in $running) {
            Stop-Process -InputObject $process -Force -ErrorAction SilentlyContinue
            [void]$process.WaitForExit(10000)
        }
        $running.Count -gt 0
    }

    # A program without a console, so PowerShell would not wait for it by itself.
    function Set-Menu($state) {
        $process = Start-Process $exe -ArgumentList 'context-menu', $state -PassThru -Wait
        if ($process.ExitCode -ne 0) { throw "Renver could not turn its right-click menu $state." }
    }

    function Remove-Ours {
        foreach ($name in $ours) {
            # A program that has just ended can hold its files a moment longer.
            for ($try = 1; ; $try++) {
                try {
                    Get-Item (Join-Path $folder $name) -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force
                    break
                } catch {
                    if ($try -ge 20) { throw }
                    Start-Sleep -Milliseconds 250
                }
            }
        }
    }

    # The checksum lies next to the ZIP, so who can swap one can swap both.
    # GitHub's signed proof names the commit and the workflow that built the
    # ZIP. Only GitHub's own program gh can check it, and it needs no login.
    function Test-Origin($file, $version) {
        # Through cmd, because Windows PowerShell takes what gh writes to
        # its error output for a failure of this script.
        cmd /c 'gh attestation verify --help >nul 2>nul'
        if ($LASTEXITCODE -ne 0) {
            Note "With GitHub's program gh installed, this would also check who built the download."
            return
        }
        # The first releases have the proof only on GitHub, not as a file.
        if ($version -match '^0\.1\.[0-8]-') {
            Note "Release $version has no proof file, so who built it is not checked."
            return
        }
        $proof = Join-Path (Split-Path $file) 'proof.jsonl'
        try {
            Get-File "https://github.com/$repo/releases/download/v$version/renver-$version.attestation.jsonl" $proof
        } catch {
            throw "The proof of who built $(Split-Path $file -Leaf) did not download, so it was not installed. $($_.Exception.GetBaseException().Message)"
        }
        $said = cmd /c "gh attestation verify ""$file"" --repo $repo --source-ref refs/tags/v$version --bundle ""$proof"" 2>&1"
        if ($LASTEXITCODE -ne 0) {
            throw "gh could not confirm that $repo built $(Split-Path $file -Leaf), so it was not installed. $($said | Select-Object -Last 1)"
        }
        Ok "Built by $repo on GitHub from the tag v$version, checked with gh"
    }

    # The installer of Renver Clips has a folder and an uninstall entry of its own.
    function Install-Clips($version) {
        $temp = Join-Path $programs 'Renver Clips.new'
        try {
            if (Test-Path $temp) { Remove-Item $temp -Recurse -Force }
            [void](New-Item $temp -ItemType Directory -Force)
            $name = "renver-clips-$version-windows-x86_64-setup.exe"
            $url = "https://github.com/$repo/releases/download/v$version/$name"
            $file = Join-Path $temp $name
            Get-File "$url.sha256" "$file.sha256"
            Get-File $url $file
            $want = ((Get-Content "$file.sha256" -Raw) -split '\s+')[0]
            if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $want) { throw 'The download does not match its SHA-256.' }
            Ok ('Renver Clips {0}, {1:N0} MB, SHA-256 matches' -f $version, ((Get-Item $file).Length / 1MB))
            Test-Origin $file $version
            $process = Start-Process $file -ArgumentList '/S' -PassThru -Wait
            if ($process.ExitCode -eq 2) { throw 'Renver Clips is still open. Close it first.' }
            if ($process.ExitCode -ne 0) { throw "Its installer ended with $($process.ExitCode)." }
            if ($hasClips) { Ok 'Renver Clips is updated' } else { Ok 'Renver Clips is in the Start menu' }
        } catch {
            # Renver itself is installed by now.
            $done = if ($hasClips) { 'updated' } else { 'installed' }
            Say "    $(Pink '!') Renver Clips was not $done. $($_.Exception.GetBaseException().Message)"
            Note 'To try again, run this installer once more.'
        } finally {
            if (Test-Path $temp) { Remove-Item $temp -Recurse -Force -ErrorAction SilentlyContinue }
        }
    }

    function Get-File($url, $file) {
        $answer = ([Net.HttpWebRequest]::Create($url)).GetResponse()
        try {
            $total = $answer.ContentLength
            $from = $answer.GetResponseStream()
            $to = [IO.File]::Create($file)
            try {
                $buffer = New-Object byte[] 262144
                $done = 0L
                $shown = -1
                while (($count = $from.Read($buffer, 0, $buffer.Length)) -gt 0) {
                    $to.Write($buffer, 0, $count)
                    $done += $count
                    $part = if ($total -gt 0) { [int][Math]::Floor(100 * $done / $total) } else { 0 }
                    if ($colour -and $part -ne $shown) {
                        $shown = $part
                        Write-Host -NoNewline ("`r    {0} {1}" -f (Bar ([int]($part * 0.3)) 30), (Grey ('{0,3}%  {1:N1} MB ' -f $part, ($done / 1MB))))
                    }
                }
            } finally { $to.Dispose() }
            if ($total -gt 0 -and $done -ne $total) { throw 'The download stopped halfway. Run the installer again.' }
        } finally {
            $answer.Dispose()
            if ($colour) { Write-Host -NoNewline "`r$esc[K" }
        }
    }

    # The newest release that has a build for Windows. Not every release has one.
    function Find-Version {
        try {
            $releases = Invoke-RestMethod "https://api.github.com/repos/$repo/releases?per_page=30" -Headers @{ 'User-Agent' = 'renver-installer' }
        } catch {
            # The API answers an address only 60 times an hour. This page forwards
            # to the newest release and has no such limit.
            $request = [Net.WebRequest]::Create("https://github.com/$repo/releases/latest")
            $request.AllowAutoRedirect = $false
            $answer = $request.GetResponse()
            $to = $answer.Headers['Location']
            $answer.Close()
            if ($to -notmatch '/releases/tag/v([^/]+)$') { throw 'GitHub did not name the newest release. Try again, or choose one with -Version.' }
            return $Matches[1]
        }
        foreach ($release in $releases) {
            foreach ($asset in $release.assets) {
                if (-not $release.draft -and $asset.name -match '^renver-(.+)-windows-x86_64\.zip$' -and $release.tag_name -eq "v$($Matches[1])") {
                    return $Matches[1]
                }
            }
        }
        throw 'No release of Renver has a build for Windows yet.'
    }

    # --- Uninstall -----------------------------------------------------------

    if ($Uninstall) {
        Banner
        Step 1 1 'REMOVE'
        # This may run from the folder that goes away.
        Set-Location $env:USERPROFILE
        if (Test-Path $exe) { Set-Menu 'off'; Ok 'Right-click menu cleaned' }
        if (Stop-Renver) { Ok 'Renver stopped' }
        if (Has-Value $run 'Renver') { Remove-ItemProperty $run -Name Renver }
        if (Test-Path $shortcut) { Remove-Item $shortcut }
        if (Test-Path $folder) {
            Remove-Ours
            if (-not (Get-ChildItem $folder -Force)) { Remove-Item $folder }
        }
        if (Test-Path $entry) { Remove-Item $entry -Recurse }
        Ok 'Renver is removed'
        Note 'Your clips and settings are still there. The settings are in %APPDATA%\Renver.'
        if (Test-Path $clipsExe) { Note 'Renver Clips stays. It has an entry of its own under Settings > Apps.' }
        Say ''
        return
    }

    # --- Install -------------------------------------------------------------

    Banner

    Step 1 5 'CHECK'
    $build = [Environment]::OSVersion.Version.Build
    if (-not [Environment]::Is64BitProcess -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {
        throw 'Renver needs 64-bit Windows on an Intel or AMD processor, and a 64-bit PowerShell.'
    }
    if ($build -lt 19041) { throw "Renver needs Windows 10 version 2004 or newer. This is build $build." }
    Ok "Windows build $build"
    $update = Test-Path $exe
    $hadMenu = Test-Path $menu
    if ($update) { Ok "Renver $((Get-Item $exe).VersionInfo.ProductVersion) is installed and gets updated" }

    try {
        if (Test-Path $staging) { Remove-Item $staging -Recurse -Force }
        [void](New-Item $staging -ItemType Directory -Force)

        Step 2 5 'DOWNLOAD'
        if ($Zip) {
            $file = (Resolve-Path -LiteralPath $Zip).ProviderPath
            Ok "Using $file"
        } else {
            [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
            if (-not $Version) { $Version = Find-Version }
            $Version = $Version -replace '^v', ''
            $name = "renver-$Version-windows-x86_64.zip"
            $url = "https://github.com/$repo/releases/download/v$Version/$name"
            $file = Join-Path $staging $name
            try {
                Get-File "$url.sha256" "$file.sha256"
                Get-File $url $file
            } catch {
                throw "Release $Version for Windows did not download. $($_.Exception.GetBaseException().Message)"
            }
            $want = ((Get-Content "$file.sha256" -Raw) -split '\s+')[0]
            if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $want) {
                $done = if ($update) { 'changed' } else { 'installed' }
                throw "The download does not match its SHA-256, so nothing was $done. Run the installer again."
            }
            Ok ('Renver {0}, {1:N0} MB, SHA-256 matches' -f $Version, ((Get-Item $file).Length / 1MB))
            Test-Origin $file $Version
        }

        if ($update) { Step 3 5 'UPDATE' } else { Step 3 5 'INSTALL' }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $files = Join-Path $staging 'files'
        [IO.Compression.ZipFile]::ExtractToDirectory($file, $files)
        if (-not (Test-Path (Join-Path $files 'renver.exe'))) { throw "There is no renver.exe in $file." }
        # Only now, with everything ready, does the old one go.
        if (Stop-Renver) { Note 'The running Renver was stopped. Its buffer is gone.' }
        [void](New-Item $folder -ItemType Directory -Force)
        Remove-Ours
        Get-ChildItem $files | Move-Item -Destination $folder
    } finally {
        if (Test-Path $staging) { Remove-Item $staging -Recurse -Force -ErrorAction SilentlyContinue }
    }
    Ok "Files are in $folder"

    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
    $link.TargetPath = $exe
    $link.WorkingDirectory = $folder
    $link.Description = 'Instant replay for gamers'
    $link.Save()
    Ok 'Start menu entry'

    $installed = (Get-Item $exe).VersionInfo.ProductVersion
    $size = [int]((Get-ChildItem $folder -Recurse -File | Measure-Object Length -Sum).Sum / 1KB)
    [void](New-Item $entry -Force)
    $values = @{
        DisplayName = 'Renver'; DisplayVersion = $installed; Publisher = 'zParik'; DisplayIcon = $exe
        InstallLocation = $folder; URLInfoAbout = "https://github.com/$repo"
        UninstallString = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$folder\install.ps1`" -Uninstall"
    }
    foreach ($name in $values.Keys) { Set-ItemProperty $entry -Name $name -Value $values[$name] }
    foreach ($name in 'NoModify', 'NoRepair') { Set-ItemProperty $entry -Name $name -Value 1 -Type DWord }
    Set-ItemProperty $entry -Name EstimatedSize -Value $size -Type DWord
    Ok 'Uninstall entry under Settings > Apps'

    # An update keeps what was chosen before.
    if ($NoContextMenu -or ($update -and -not $hadMenu)) {
        Set-Menu 'off'
    } else {
        Set-Menu 'on'
        Ok '"Edit with Renver" in the right-click menu of videos'
        if ($build -ge 22000) { Note 'Windows 11 shows it under "Show more options".' }
    }

    Step 4 5 'CLIPS'
    $hasClips = Test-Path $clipsExe
    if ($installed -match '^0\.(1\.|2\.[0-5]-)') {
        Note "Renver $installed has no Renver Clips."
    } else {
        $wants = if ($Clips) { $true }
        elseif ($NoClips) { $false }
        # With -Zip nothing is downloaded.
        elseif ($Zip) { $false }
        elseif ($asks -and -not $hasClips) {
            Note 'Optional: Renver Clips is an app to look through your clips. It plays all audio'
            Note 'tracks at once, cuts out the good part, and makes copies for Discord. 54 MB.'
            Write-Host -NoNewline "    $(Pink '?') Do you want to install the Renver Clips companion app? $(Grey '[y/N]') "
            (Read-Host) -match '^\s*y'
        } else { $hasClips }
        if ($wants) { Install-Clips $installed }
        elseif ($hasClips) { Ok 'Renver Clips stays as it is' }
        else { Ok 'Renver Clips is not installed. To add it later, run this installer again.' }
    }

    Step 5 5 'START'
    $starts = if ($Autostart) { $true }
    elseif ($NoAutostart) { $false }
    elseif ($update) { Has-Value $run 'Renver' }
    elseif ($asks) {
        Write-Host -NoNewline "    $(Pink '?') Start Renver when you sign in to Windows? $(Grey '[Y/n]') "
        (Read-Host) -notmatch '^\s*n'
    } else { $false }
    if ($starts) {
        if (-not (Test-Path $run)) { [void](New-Item $run) }
        Set-ItemProperty $run -Name Renver -Value "`"$exe`""
        Ok 'Renver starts with Windows'
    } elseif (Has-Value $run 'Renver') {
        Remove-ItemProperty $run -Name Renver
    }
    if (-not $NoStart) {
        Start-Process $exe -WorkingDirectory $folder
        Ok 'Renver is running. Its icon is beside the clock.'
    }

    Say ''
    Say "  $(Pink "Renver $installed is ready.")"
    Say "    $(Pink 'CTRL+F10') saves a clip, $(Pink 'CTRL+F9') opens the settings over your game."
    Say "    $(Grey 'Those are the default keys. Changed ones stay as they are.')"
    Say ''
}

# `exit` would close the window in which someone ran this with iex.
try {
    Invoke-RenverSetup
} catch {
    Write-Host ''
    Write-Host "    x $($_.Exception.Message)" -ForegroundColor Magenta
    Write-Host '      Help: https://github.com/zParik/Renver/issues'
    Write-Host ''
    # As a file it has a caller that wants to know.
    if ($PSCommandPath) { exit 1 }
}
