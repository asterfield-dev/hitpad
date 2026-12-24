# SPDX-License-Identifier: Apache-2.0
# Tries the effect of hitpad in a microphone of a real Windows, and puts everything back.
#
#   powershell -ExecutionPolicy Bypass -File check-apo.ps1 -Tools <folder> [-Microphone <part of its name>] [-Yes]
#   powershell -ExecutionPolicy Bypass -File check-apo.ps1 -Restore
#
# Run it on the desktop, in a PowerShell with the rights of an administrator. -Tools is a folder
# with microphone.exe (crates/platform/examples, built with HITPAD_APO_DLL) and live.exe
# (crates/apo/examples). Without -Microphone it takes the default one. With VB-CABLE installed,
# -Microphone "CABLE Output" also compares the voice bit for bit.
#
# What it changes: it installs the effect as hitpad does (values of the microphone in the registry,
# three classes, a folder in Program Files) and restarts Windows Audio a few times. All programs
# lose their sound for a second or two each time. Not in the middle of a call.
#
# How it goes back: the values are saved first, and a task of Windows is made that puts them back
# in 20 minutes or at the next start, whatever comes first. So the way back does not depend on
# this window. At the end the script does the same itself, compares, and removes the task.
param([string]$Tools, [string]$Microphone, [switch]$Yes, [switch]$Restore)
$ErrorActionPreference = 'Stop'

$Store = Join-Path $env:ProgramFiles 'Hitpad check'
$Saved = Join-Path $Store 'before.xml'
$Task = 'hitpad check - put the microphone back'
$Mics = 'SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture'
$Audio = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Audio'
$Records = 'SOFTWARE\hitpad\Microphone'
$Folder = Join-Path $env:ProgramFiles 'Hitpad Microphone'
$Classes = '{e68283d4-eeef-4dd1-9057-f77e4a691814}', '{d74b2f0b-cd90-4c54-83dd-902eaa41110a}', '{a3d3a8b8-6f31-4441-9e45-89f7082bb6ea}'
# What Windows keeps beside: the format of calls, and how often effects failed
$Kept = '{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},4', '{33b83365-ab41-4b3b-8f32-ab8d96168070},4',
'{b3f8fa53-0004-438e-9003-51a46e139bfc},8', '{b3f8fa53-0004-438e-9003-51a46e139bfc},9',
'{b3f8fa53-0004-438e-9003-51a46e139bfc},32', '{b3f8fa53-0004-438e-9003-51a46e139bfc},35',
'{b3f8fa53-0004-438e-9003-51a46e139bfc},31', '{b3f8fa53-0004-438e-9003-51a46e139bfc},33',
'{b3f8fa53-0004-438e-9003-51a46e139bfc},34'
$Machine = [Microsoft.Win32.Registry]::LocalMachine

# ---- What stands in the registry ----

function Read-Values($path, $only) {
    $key = $Machine.OpenSubKey($path)
    if (-not $key) { return }
    foreach ($name in $key.GetValueNames()) {
        if ($only -and $name -notin $only) { continue }
        [pscustomobject]@{
            Path = $path; Name = $name; Kind = "$($key.GetValueKind($name))"
            Value = $key.GetValue($name, $null, 'DoNotExpandEnvironmentNames')
        }
    }
    $key.Close()
}

function Read-All {
    $ids = $Machine.OpenSubKey($Mics).GetSubKeyNames()
    [pscustomobject]@{
        Ids = $ids
        Values = @(
            foreach ($id in $ids) {
                Read-Values "$Mics\$id\FxProperties"
                Read-Values "$Mics\$id\Properties" $Kept
            }
            Read-Values $Audio @('DisableProtectedAudioDG')
        )
        Rights = @(foreach ($id in $ids) {
                $path = "HKLM:\$Mics\$id\FxProperties"
                if (Test-Path $path) { "$id $((Get-Acl $path).Sddl)" }
            })
        Ours = @(
            foreach ($class in $Classes) {
                "HKLM:\SOFTWARE\Classes\CLSID\$class", "HKLM:\SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\$class"
            }
            'HKLM:\SOFTWARE\hitpad', $Folder
        ) | Where-Object { Test-Path -LiteralPath $_ }
    }
}

function Show-Value($v) { "$($v.Path.Replace($Mics, '...')) $($v.Name) [$($v.Kind)] = $(@($v.Value) -join ' ')" }

# What is different now, in words. Empty when all is as it was.
function Compare-All($before, $now) {
    foreach ($id in $before.Ids) { if ($id -notin $now.Ids) { "the microphone $id is gone" } }
    # A microphone that was plugged in since is not our business.
    $new = { $id = $_.Path.Substring([Math]::Min($Mics.Length + 1, $_.Path.Length)).Split('\')[0]; $id -and $_.Path.StartsWith($Mics) -and $id -notin $before.Ids }
    $was = @($before.Values | ForEach-Object { Show-Value $_ })
    $is = @($now.Values | Where-Object { -not (& $new) } | ForEach-Object { Show-Value $_ })
    $was | Where-Object { $_ -notin $is } | ForEach-Object { "missing: $_" }
    $is | Where-Object { $_ -notin $was } | ForEach-Object { "extra:   $_" }
    $before.Rights | Where-Object { $_ -notin $now.Rights } | ForEach-Object { "other rights: $_" }
    $now.Ours | Where-Object { $_ -notin $before.Ours } | ForEach-Object { "left behind: $_" }
}

# ---- The way back ----

# First the remover of hitpad itself, then by hand whatever it left. Gives what it had left.
function Restore-All {
    $before = Import-Clixml $Saved
    Stop-Tools
    # Without a question of Windows: the task has nobody to ask.
    Run microphone --microphone-effect remove | Out-Host
    $left = @(Compare-All $before (Read-All))
    if ($left) {
        # While it runs, it writes into the same values.
        $others = (Get-Service Audiosrv).DependentServices | Where-Object Status -EQ 'Running'
        Stop-Service Audiosrv -Force
        foreach ($id in $before.Ids) {
            foreach ($part in 'FxProperties', 'Properties') {
                $path = "$Mics\$id\$part"
                $only = if ($part -eq 'Properties') { $Kept }
                $now = @(Read-Values $path $only)
                $want = @($before.Values | Where-Object Path -EQ $path)
                if (-not $now -and -not $want) { continue }
                # An administrator has these two rights there and no others.
                $key = $Machine.OpenSubKey($path, 'ReadWriteSubTree', 'QueryValues, SetValue')
                if (-not $key) { continue }
                foreach ($v in $now) { if ($v.Name -notin $want.Name) { $key.DeleteValue($v.Name, $false) } }
                foreach ($v in $want) {
                    $value = switch ($v.Kind) {
                        'MultiString' { , [string[]]@($v.Value) }
                        'Binary' { , [byte[]]@($v.Value) }
                        default { $v.Value }
                    }
                    $key.SetValue($v.Name, $value, $v.Kind)
                }
                $key.Close()
            }
        }
        $key = $before.Values | Where-Object Path -EQ $Audio
        if ($key) { Set-ItemProperty "HKLM:\$Audio" DisableProtectedAudioDG $key.Value -Type DWord }
        else { Remove-ItemProperty "HKLM:\$Audio" DisableProtectedAudioDG -ErrorAction SilentlyContinue }
        Start-Service Audiosrv
        $others | Start-Service -ErrorAction SilentlyContinue
        foreach ($path in (Read-All).Ours) {
            if ($path -notin $before.Ours) { Remove-Item -LiteralPath $path -Recurse -Force -ErrorAction SilentlyContinue }
        }
    }
    if ((Get-Service Audiosrv).Status -ne 'Running') { Start-Service Audiosrv }
    $left
}

function Stop-Tools {
    Get-Process live, microphone -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$Store\*" } |
        Stop-Process -Force -ErrorAction SilentlyContinue
}

# Only when everything is as it was: until then the task and the saved values stay.
function Remove-Net {
    $wrong = @(Compare-All (Import-Clixml $Saved) (Read-All))
    if ($wrong) {
        $wrong | ForEach-Object { Write-Host "  $_" }
        Write-Host "Not everything is back. The saved values stay in $Saved, the task tries again at the next start."
        return $false
    }
    Unregister-ScheduledTask -TaskName $Task -Confirm:$false -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $Store -Recurse -Force -ErrorAction SilentlyContinue
    return $true
}

# ---- Checks ----

$script:Failed = 0
function Check($what, $good, $detail) {
    if (-not $good) { $script:Failed++ }
    Write-Host "$(if ($good) { 'ok    ' } else { 'FAILED' }) $what$(if ($detail) { ": $detail" })"
}

# What a tool says, its errors too. Windows PowerShell takes a line on stderr for a failure.
function Run($tool) {
    $ErrorActionPreference = 'Continue'
    & "$Store\$tool.exe" @args 2>&1 | ForEach-Object { "$_" }
}

function Start-Live($arguments, $log) {
    Start-Process "$Store\live.exe" $arguments -WindowStyle Hidden -PassThru -RedirectStandardOutput "$Store\$log.txt" `
        -RedirectStandardError "$Store\$log-errors.txt"
}

function Record($way, $seconds, $file) {
    $said = Run live record $Name $way $seconds "$Store\$file.wav"
    [pscustomobject]@{ Good = $LASTEXITCODE -eq 0; Said = "$said".Replace("$Store\", '') }
}

function Test-Effect($before) {
    $cable = $Name -like 'CABLE Output*'
    $ways = 'default', 'chat', 'raw'
    foreach ($way in $ways) {
        $heard = Record $way 1 "before-$way"
        Check "the microphone before, $way" $heard.Good $heard.Said
    }
    if ($cable) {
        $noise = Start-Live '"play" "CABLE Input" 0 8' 'noise'
        Start-Sleep 1
        Check 'the voice before' (Record raw 5 'voice-before').Good
        $noise.WaitForExit()
    }

    $said = Run microphone install $Name
    Check 'install' ($LASTEXITCODE -eq 0) "$said"
    if ($LASTEXITCODE -ne 0) { return }
    $said = Run microphone list | Where-Object { $_ -like "*$Id*Ready*" }
    Check 'hitpad says it is ready' ([bool]$said) "$($said | Select-Object -First 1)"
    $key = { Read-Values $Audio @('DisableProtectedAudioDG') | ForEach-Object Value }
    Check 'the protection of the audio engine is as before' ("$(& $key)" -eq "$($before.Values | Where-Object Path -EQ $Audio | ForEach-Object Value)")

    foreach ($way in $ways) {
        $heard = Record $way 1 "silent-$way"
        Check "the microphone with the effect and without hitpad, $way" $heard.Good $heard.Said
    }
    if ($cable) {
        $noise = Start-Live '"play" "CABLE Input" 0 8' 'noise'
        Start-Sleep 1
        Check 'the voice with the effect' (Record raw 5 'voice-with').Good
        $noise.WaitForExit()
        $same = "$(Run live same "$Store\voice-before.wav" "$Store\voice-with.wav")"
        # Shorter than the recording: they start at other moments, and a busy computer drops blocks.
        Check 'the voice is the same bit for bit' ([double]($same -replace '[^\d.]') -ge 1) $same
    }

    foreach ($way in $ways) {
        $feed = Start-Live "feed `"$Folder\$Id.link`" 1000 0.1 5" "feed-$way"
        Start-Sleep -Milliseconds 500
        $heard = Record $way 3 "sound-$way"
        $feed.WaitForExit()
        $tone = "$(Run live tone "$Store\sound-$way.wav" 1000)"
        $loud = if ($tone -match 'tone ([\d.]+)') { [double]$Matches[1] } else { 0 }
        Check "a sound at 0.1 arrives, $way" ($heard.Good -and [Math]::Abs($loud - 0.1) -lt 0.01) $tone
        Get-Content "$Store\feed-$way.txt" | ForEach-Object { Write-Host "         $_" }
    }

    $open = Start-Live "record `"$Name`" default 6 `"$Store\open.wav`"" 'open'
    Start-Sleep 2
    Restart-Service Audiosrv -Force
    $open.WaitForExit()
    $heard = Record default 1 'restarted'
    Check 'the microphone after a restart of Windows Audio' $heard.Good $heard.Said
}

# ---- Here it begins ----

$me = New-Object Security.Principal.WindowsPrincipal ([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $me.IsInRole('Administrators')) { throw 'Start it in a PowerShell with the rights of an administrator.' }

if ($Restore) {
    if (-not (Test-Path $Saved)) { 'Nothing to put back.'; exit 0 }
    Restore-All | ForEach-Object { "put back by hand: $_" }
    if (Remove-Net) { 'Everything is as it was.'; exit 0 } else { exit 1 }
}

if (Test-Path $Saved) { throw 'An earlier run did not end. First: check-apo.ps1 -Restore' }
if (Test-Path "HKLM:\$Records") { throw 'The effect is installed already. Remove it in hitpad first.' }
foreach ($tool in 'microphone.exe', 'live.exe') {
    if (-not $Tools -or -not (Test-Path (Join-Path $Tools $tool))) { throw "-Tools: no $tool there" }
}
$found = & (Join-Path $Tools 'microphone.exe') list | Where-Object { $_ -match '^\{[0-9a-fA-F-]+\} ' }
$line = $found | Where-Object { if ($Microphone) { $_ -like "*$Microphone*" } else { $_ -like '*, default*' } } | Select-Object -First 1
if (-not $line) { throw "No such microphone. There are:`n$($found -join "`n")" }
$Id, $rest = $line -split ' ', 2
$Name = $rest -replace ': (Absent|Ready|Lost|Off|Outdated)(,.*)?$'

"Microphone: $Name"
'The effect goes into it and out again. The sound of all programs stops a few times.'
if (-not $Yes -and (Read-Host 'Go on? (y/n)') -ne 'y') { exit 0 }

$ok = $false
try {
    New-Item -ItemType Directory -Force $Store | Out-Null
    foreach ($tool in 'microphone.exe', 'live.exe') { Copy-Item (Join-Path $Tools $tool) $Store }
    # The first call on a microphone makes Windows write down its format. That is not our doing.
    Record chat 1 'first' | Out-Null
    $before = Read-All
    Copy-Item $PSCommandPath "$Store\check-apo.ps1"
    # Last of the files: without it there is nothing to put back.
    $before | Export-Clixml $Saved
    $action = New-ScheduledTaskAction -Execute "$PSHOME\powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File `"$Store\check-apo.ps1`" -Restore"
    $when = (New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(20)), (New-ScheduledTaskTrigger -AtStartup)
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable
    $system = New-ScheduledTaskPrincipal -UserId 'S-1-5-18' -RunLevel Highest
    Register-ScheduledTask -TaskName $Task -Action $action -Trigger $when -Settings $settings -Principal $system | Out-Null
    Test-Effect $before
} catch {
    Check 'the script itself' $false "$_ $($_.InvocationInfo.PositionMessage)"
} finally {
    if (Test-Path $Saved) {
        $left = @(Restore-All)
        Check 'removing brings everything back' (-not $left) ($left -join "`n         ")
        $ok = Remove-Net
    } else {
        Remove-Item -LiteralPath $Store -Recurse -Force -ErrorAction SilentlyContinue
        $ok = $true
    }
}
"$(if ($script:Failed) { "$script:Failed checks failed" } else { 'All checks passed' }). $(if ($ok) { 'Everything is as it was.' })"
exit [int]($script:Failed -gt 0 -or -not $ok)
