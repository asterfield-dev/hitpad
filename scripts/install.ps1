# SPDX-License-Identifier: Apache-2.0
# Installs hitpad on Windows, or updates it:
#
#   irm https://raw.githubusercontent.com/asterfield-dev/hitpad/main/scripts/install.ps1 | iex
#
# Takes the installer of the newest release from GitHub, compares it with the SHA256SUMS of that
# release and runs it without its window. It needs no administrator rights. A hitpad that runs is
# closed and started again.
#
# $env:HITPAD_VERSION = '0.1.0' takes that version. $env:NO_COLOR = 1 leaves out the picture.
# HITPAD_RELEASES replaces the address of the releases, for tests. For Windows PowerShell 5.1 and
# PowerShell 7. The signs outside of ASCII are numbers: 5.1 reads a file in the old code page.

# In a block, so half of a script that did not arrive in full does nothing.
& {
    $ErrorActionPreference = 'Stop'
    # Drawing the progress makes a download in Windows PowerShell many times slower.
    $ProgressPreference = 'SilentlyContinue'
    $releases = 'https://github.com/asterfield-dev/hitpad/releases'
    if ($env:HITPAD_RELEASES) { $releases = $env:HITPAD_RELEASES }
    $api = 'https://api.github.com/repos/asterfield-dev/hitpad/releases'

    # The picture: the mark of hitpad. The bubble fills with what is downloaded, the tiles play
    # meanwhile, and rings run from them over the dots. $p is all it remembers.
    $esc = [string][char]27
    $p = @{ On = $false; Rows = 0; Full = 0.0; Goal = 0.0; Hits = @(); Beat = 0; Due = 0.1; Bubble = ''; Clock = [Diagnostics.Stopwatch]::StartNew() }
    $font = @{
        '0' = '####.##.##.####'; '1' = '.#.##..#..#.###'; '2' = '##...#.#.#..###'; '3' = '##...#.#...###.'
        '4' = '#.##.####..#..#'; '5' = '####..##...###.'; '6' = '.###..####.####'; '7' = '###..#..#..#..#'
        '8' = '####.#####.####'; '9' = '####.####..###.'; '%' = '#.#..#.#.#..#.#'; 'D' = '##.#.##.##.###.'
        'O' = '####.##.##.####'; 'N' = '#..###.##.###..##..#'; 'E' = '####..##.#..###'
    }
    $tiles = @(@(5, 2), @(15, 2), @(25, 2), @(25, 7), @(5, 7))
    $dots = foreach ($y in 2, 4, 6, 8, 10, 12, 14) {
        foreach ($x in 5, 9, 13, 17, 21, 25, 29, 33, 37, 41, 45, 49, 53, 57) {
            $onMark = $x -lt 33 -and ($y -in 8, 10 -or ($y -in 2, 4 -and $x -ne 13))
            $onTail = $y -gt 10 -and $x -lt 35 - 2 * $y
            $onText = $x -gt 32 -and $y -gt 2 -and $y -lt 10
            if (-not ($onMark -or $onTail -or $onText)) { , @($x, $y) }
        }
    }

    # 0 is the field, 1 a tile, 2 white.
    function Get-Shade([double]$v) {
        if ($v -lt 1) { return '2;{0};{1};{2}' -f [int](68 + 94 * $v), [int](60 + 98 * $v), [int](176 + 42 * $v) }
        $v = [Math]::Min($v, 2) - 1
        '2;{0};{1};{2}' -f [int](162 + 93 * $v), [int](158 + 97 * $v), [int](218 + 37 * $v)
    }
    # The cursor waits below the picture, every part of it is reached from there.
    function Set-At([int]$x, [int]$y, [string]$text) {
        "$esc[$(17 - $y)A$esc[$($x + 3)G$text$esc[0m$esc[$(17 - $y)B"
    }
    function Get-Ink([double]$ink, [double]$back = 0) { "$esc[38;$(Get-Shade $ink);48;$(Get-Shade $back)m" }

    function Show-Card {
        $low = [string][char]0x2584; $up = [string][char]0x2580
        $edge = "$esc[38;$(Get-Shade 0)m"; $fill = "$esc[48;$(Get-Shade 0)m"
        $rows = @("$edge  $($low * 58)", "$edge$low$fill$(' ' * 60)$esc[0m$edge$low")
        $rows += , "$fill$(' ' * 62)" * 13
        $rows += "$edge$up$fill$(' ' * 60)$esc[0m$edge$up", "$edge  $($up * 58)"
        $Host.UI.Write("$esc[?25l`n" + (($rows | ForEach-Object { "  $_$esc[0m`n" }) -join ''))
        $Host.UI.Write((Set-At 35 3 "$(Get-Ink 2)$esc[1mhitpad") + (Set-At 35 4 "$(Get-Ink 1)$version"))
    }

    function Get-Bubble([string]$word) {
        $points = @{}
        $width = -1
        foreach ($letter in $word.ToCharArray()) { $width += $font["$letter"].Length / 5 + 1 }
        $x = [Math]::Floor((18 - $width) / 2)
        foreach ($letter in $word.ToCharArray()) {
            $signs = $font["$letter"]; $wide = $signs.Length / 5
            for ($i = 0; $i -lt $signs.Length; $i++) {
                if ($signs[$i] -eq '#') { $points["$($x + $i % $wide),$([Math]::Floor($i / $wide))"] = 1 }
            }
            $x += $wide + 1
        }
        $edge = $p.Full * 18
        $out = ''
        for ($row = 0; $row -lt 8; $row++) {
            $line = ''; $last = ''
            for ($x = 0; $x -lt 18; $x++) {
                $pair = foreach ($y in (2 * $row), (2 * $row + 1)) {
                    if ($y -gt 7 -and $x -ge 16 - $y) { 0 }
                    elseif ($points["$x,$($y - 2)"]) { if ($x -lt $edge) { 0 } else { 2 } }
                    elseif ($x -lt $edge) { 2 } else { 0.42 }
                }
                $pen = Get-Ink $pair[0] $pair[1]
                if ($pen -ne $last) { $line += $pen; $last = $pen }
                $line += if ($pair[0] -eq $pair[1]) { ' ' } else { [char]0x2580 }
            }
            $out += Set-At 5 (7 + $row) $line
        }
        $out
    }

    function Show-Frame([string]$word) {
        $now = $p.Clock.Elapsed.TotalSeconds
        $out = "$esc[?2026h"
        $p.Hits = @($p.Hits | Where-Object { $now - $_[0] -lt 2.1 })
        for ($i = 0; $i -lt 4; $i++) {
            $age = 1.0
            foreach ($hit in $p.Hits) { if ($hit[1] -eq $i) { $age = $now - $hit[0] } }
            $ink = Get-Ink 2 $(if ($age -lt 0.5) { 2 - 2 * $age } else { 1 })
            for ($row = 0; $row -lt 4; $row++) { $out += Set-At $tiles[$i][0] ($tiles[$i][1] + $row) "$ink        " }
        }
        foreach ($dot in $dots) {
            $v = 0.0
            foreach ($hit in $p.Hits) {
                $far = ($now - $hit[0]) * 34
                $dx = $dot[0] - $tiles[$hit[1]][0] - 4; $dy = 2 * ($dot[1] - $tiles[$hit[1]][1] - 2)
                $d = [Math]::Sqrt($dx * $dx + $dy * $dy) - $far
                if ($far -lt 70 -and $d -gt -4 -and $d -lt 4) { $v += (1 - $d * $d / 16) * (1 - $far / 70) }
            }
            $v = [Math]::Min($v, 1)
            $out += Set-At $dot[0] $dot[1] ((Get-Ink (0.3 + 1.7 * $v)) + $(if ($v -gt 0.4) { [char]0x2022 } else { [char]0xB7 }))
        }
        $bubble = "$word $([Math]::Ceiling($p.Full * 18))"
        if ($bubble -ne $p.Bubble) { $out += Get-Bubble $word; $p.Bubble = $bubble }
        $Host.UI.Write("$out$esc[?2026l")
        Start-Sleep -Milliseconds 15
    }

    function Add-Hit([int]$tile) { $p.Hits += , @($p.Clock.Elapsed.TotalSeconds, $tile) }

    # One frame of the work, it is called until the work is done.
    function Update-Picture {
        if (-not $p.On) { Start-Sleep -Milliseconds 50; return }
        if ($p.Clock.Elapsed.TotalSeconds -ge $p.Due) {
            Add-Hit (0, 2, 1, 3, 2, 0, 3, 1)[$p.Beat++ % 8]
            $p.Due = $p.Clock.Elapsed.TotalSeconds + 0.42
        }
        $p.Full += ($p.Goal - $p.Full) * 0.3
        if ($p.Goal -eq 1 -and $p.Full -gt 0.97) { $p.Full = 1.0 }
        Show-Frame "$([int]($p.Full * 100))%"
    }

    function Write-Step([char]$sign, [string]$text, [double]$ink) {
        if ($p.On) { $Host.UI.Write((Set-At 35 (7 + $p.Rows) "$(Get-Ink 2)$sign $(Get-Ink $ink)$($text.PadRight(23))")) }
    }
    function Start-Step([string]$text) { Write-Step ([char]0x25AA) $text 1 }
    function Complete-Step([string]$text) {
        Write-Step ([char]0x221A) $text 1.6
        $p.Rows++
        if (-not $p.On) { Write-Host $text }
    }

    # The end: the tiles in turn, then the bubble.
    function Complete-Picture {
        while ($p.Full -lt 1) { Update-Picture }
        foreach ($tile in 0..3) {
            Add-Hit $tile
            $next = $p.Clock.Elapsed.TotalSeconds + 0.13
            while ($p.Clock.Elapsed.TotalSeconds -lt $next) { Show-Frame '100%' }
        }
        Add-Hit 4
        $next = $p.Clock.Elapsed.TotalSeconds + 1.3
        while ($p.Clock.Elapsed.TotalSeconds -lt $next) { Show-Frame 'DONE' }
        $p.Hits = @()
        Show-Frame 'DONE'
    }

    function Save-File([string]$url, [string]$path, [bool]$counts) {
        $web = New-Object Net.WebClient
        try {
            $task = $web.DownloadFileTaskAsync($url, $path)
            while (-not $task.IsCompleted) {
                if ($counts -and $web.ResponseHeaders -and [long]$web.ResponseHeaders['Content-Length'] -gt 0) {
                    $p.Goal = [Math]::Min(1, (Get-Item $path).Length / [long]$web.ResponseHeaders['Content-Length'])
                }
                Update-Picture
            }
            if ($task.IsFaulted) { throw "hitpad: $url did not download: $($task.Exception.InnerException.Message)" }
        }
        finally { $web.Dispose() }
    }

    $version = $env:HITPAD_VERSION
    if (-not $version) {
        # The stable release, and while there is none, the newest pre-release.
        try { $version = (Invoke-RestMethod "$api/latest").tag_name }
        catch { $version = @(Invoke-RestMethod "${api}?per_page=1")[0].tag_name }
    }
    if (-not $version) { throw 'hitpad: GitHub names no release' }
    $version = $version -replace '^v', ''
    $file = "hitpad-$version-windows-x64-setup.exe"
    $folder = Join-Path ([IO.Path]::GetTempPath()) "hitpad-$([guid]::NewGuid())"
    $null = New-Item -ItemType Directory $folder
    try {
        $room = $Host.UI.RawUI.WindowSize
        $p.On = $Host.UI.SupportsVirtualTerminal -and -not [Console]::IsOutputRedirected -and
            -not $env:NO_COLOR -and $room.Width -ge 66 -and $room.Height -ge 20
        if ($p.On) { Show-Card } else { Write-Host "Downloading hitpad $version" }

        Start-Step 'Downloading'
        $setup = Join-Path $folder $file
        $sums = Join-Path $folder 'SHA256SUMS'
        Save-File "$releases/download/v$version/SHA256SUMS" $sums $false
        Save-File "$releases/download/v$version/$file" $setup $true
        $p.Goal = 1
        Complete-Step ('{0:0.0} MB downloaded' -f ((Get-Item $setup).Length / 1e6))

        Start-Step 'Comparing'
        $want = foreach ($line in Get-Content $sums) {
            $sum, $name = $line -split '\s+\*?', 2
            if ($name -eq $file) { $sum }
        }
        if (-not $want -or (Get-FileHash $setup -Algorithm SHA256).Hash -ne $want) {
            throw "hitpad: $file does not match SHA256SUMS of the release"
        }
        Complete-Step 'Matches the release'

        Start-Step 'Installing'
        $run = Start-Process $setup '/S' -PassThru
        # Without asking for the handle there is no exit code. And -Wait would wait for the hitpad
        # that the installer starts again.
        $null = $run.Handle
        while (-not $run.HasExited) { Update-Picture }
        if ($run.ExitCode -ne 0) { throw "hitpad: the installer ended with $($run.ExitCode)" }
        Complete-Step 'In your programs'
        if ($p.On) { Complete-Picture }
    }
    catch {
        Write-Step ([char]0xD7) '' 1
        throw
    }
    finally {
        if ($p.On) { $Host.UI.Write("$esc[?25h`n") }
        Remove-Item $folder -Recurse -Force -ErrorAction SilentlyContinue
    }
    $place = (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\hitpad').InstallLocation
    Write-Host '  hitpad opens by itself. Its first page sets up the microphone.'
    Start-Process (Join-Path $place 'hitpad.exe')
}
