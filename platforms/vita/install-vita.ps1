<#
Puts XI on Vita on a PS Vita memory card. install-vita.bat runs it.

  install-vita.bat [-Card <drive or folder>] [-Game <FINAL FANTASY XI folder>]
                   [-Server <name or IP>] [-User <name>] [-Pass <password>]
                   [-NoGame] [-Yes]

It asks for what the options do not give. -Yes takes every default.
-NoGame leaves the game on the card as it is.

It copies to the card:
  xi-on-anything.vpk                       to the card's root
  ffxi.reg, vita.reg, run.args             to data\xi-on-anything
  the game                                 to data\xi-on-anything\SquareEnix

Everything is copied with robocopy. Other ways of copying have damaged
the card's file table. Nothing on the card is deleted. The log is
install-vita.log beside this file.

The files are looked for beside this script (a release folder) and then
in a checkout of the repository. A compressed copy of the game made by
build_vita.py setup, in data\xi-on-anything beside this script, is used
before the PC's own install.

run.args gets the port's recommended settings ($Recommended below).
A setting already in run.args keeps its value, and every other line is
kept. FFXI_D3D_WORKER=0 is the one exception: release 0.1 wrote it for
a hang that is fixed, so it is turned back on.
#>
param(
    [string]$Card,
    [string]$Game,
    [string]$Server,
    [string]$User,
    [string]$Pass,
    [switch]$NoGame,
    [switch]$Yes
)

$ErrorActionPreference = 'Stop'
$Here = $PSScriptRoot
$Repo = Join-Path $Here '..\..'
$Log = Join-Path $Here 'install-vita.log'
$AppDir = 'data\xi-on-anything'
$GameName = 'FINAL FANTASY XI'
$Packed = 'XIZFILE1'
$Recommended = [ordered]@{
    'FFXI_SCENE_CHARS' = '1'
    'FFXI_SCENELOG' = '1'
    'FFXI_POOL_DATA_MB' = '40'
    'FFXI_D3D_WORKER' = '1'
}

function Ask($question, $default) {
    if ($Yes) { return $default }
    $hint = if ($default) { " [$default]" } else { '' }
    $answer = Read-Host "$question$hint"
    if ($answer) { return $answer.Trim().Trim('"') }
    return $default
}

function First-Existing($paths) {
    foreach ($p in $paths) {
        if ($p -and (Test-Path -LiteralPath $p)) {
            return (Resolve-Path -LiteralPath $p).ProviderPath
        }
    }
    return $null
}

# robocopy fails on a quoted path that ends in a backslash.
function Clean-Path($path) {
    if ($path -match '^[A-Za-z]:\\?$') { return $path.Substring(0, 2) + '\' }
    return $path.TrimEnd('\')
}

function Robo($src, $dst, $more) {
    $a = @((Clean-Path $src), (Clean-Path $dst)) + $more +
        @('/FFT', '/R:3', '/W:5', '/NP', '/NFL', '/NJH', '/TEE', "/LOG+:$Log")
    # Out-Host keeps robocopy's lines out of the caller's return value.
    & robocopy @a | Out-Host
    # 8 and above: some files were not copied.
    if ($LASTEXITCODE -ge 8) {
        throw "robocopy could not copy everything from $src (code $LASTEXITCODE). See $Log. Run this again to copy the rest."
    }
}

function Is-Game($dir) {
    return $dir -and (Test-Path -LiteralPath (Join-Path $dir 'FFXiMain.dll'))
}

# Whether a copy of the game was compressed by vita_pack.py.
function Is-Packed($dir) {
    $dat = Join-Path $dir 'ROM\0\0.DAT'
    if (-not (Test-Path -LiteralPath $dat)) { return $false }
    $f = [IO.File]::OpenRead($dat)
    try {
        $head = New-Object byte[] 8
        [void]$f.Read($head, 0, 8)
    } finally {
        $f.Close()
    }
    return [Text.Encoding]::ASCII.GetString($head) -eq $Packed
}

function Find-Card {
    if ($Card) { return $Card }
    $drives = @(Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=2' |
        Where-Object { $_.Size })
    if ($drives.Count) {
        Write-Host 'Removable drives:'
        foreach ($d in $drives) {
            Write-Host ('  {0}  {1}  {2:N1} GB free of {3:N1}' -f $d.DeviceID,
                $d.VolumeName, ($d.FreeSpace / 1GB), ($d.Size / 1GB))
        }
    } else {
        Write-Host 'No removable drive found. On the Vita, open VitaShell and press SELECT.'
    }
    $default = if ($drives.Count -eq 1) { $drives[0].DeviceID } else { '' }
    return Ask "The Vita's drive letter" $default
}

function Find-Game {
    $found = First-Existing @(
        $Game,
        (Join-Path $Here "$AppDir\SquareEnix\$GameName"),
        "${env:ProgramFiles(x86)}\PlayOnline\SquareEnix\$GameName")
    if ($Game -and -not (Is-Game $found)) {
        throw "${Game}: no FFXiMain.dll in it."
    }
    while (-not (Is-Game $found)) {
        if ($Yes) { throw 'The game was not found. Give its folder with -Game.' }
        $found = First-Existing @(Ask "Your $GameName folder (the one with FFXiMain.dll)" '')
        if (-not (Is-Game $found)) { Write-Host 'No FFXiMain.dll in that folder.' }
    }
    return $found
}

function Free-Bytes($root) {
    $full = [IO.Path]::GetFullPath($root)
    return ([IO.DriveInfo]([IO.Path]::GetPathRoot($full))).AvailableFreeSpace
}

function Tree-Bytes($dir) {
    $sum = (Get-ChildItem -LiteralPath $dir -Recurse -File -Force |
        Measure-Object -Property Length -Sum).Sum
    if ($sum) { return $sum }
    return 0
}

function Copy-Game($source, $app) {
    $dest = Join-Path $app "SquareEnix\$GameName"
    if (Is-Game $dest) {
        if ((Is-Packed $dest) -and -not (Is-Packed $source)) {
            Write-Host 'The card holds a compressed copy of the game and this one is not.'
            Write-Host 'The game on the card is left as it is.'
            return
        }
        Write-Host 'The game is already on the card.'
        $again = Ask 'Copy its changed files again? (y/n)' 'n'
        if ($again -notmatch '^[yY]') { return }
    } else {
        Write-Host 'Measuring the game...'
        $need = Tree-Bytes $source
        $free = Free-Bytes $app
        if ($need + 200MB -gt $free) {
            throw ('The game is {0:N1} GB and the card has {1:N1} GB free.' -f
                ($need / 1GB), ($free / 1GB))
        }
        Write-Host ('Copying {0:N1} GB. This takes an hour or more. Leave the Vita in USB mode.' -f
            ($need / 1GB))
    }
    Robo $source $dest @('/E')
    $viewer = Join-Path (Split-Path $source -Parent) 'PlayOnlineViewer'
    if (Test-Path -LiteralPath $viewer) {
        Robo $viewer (Join-Path $app 'SquareEnix\PlayOnlineViewer') @('/E')
    }
}

function Option-Value($lines, $name) {
    $i = [Array]::IndexOf($lines, $name)
    if ($i -ge 0 -and $i + 1 -lt $lines.Count) { return $lines[$i + 1] }
    return ''
}

# run.args holds one option or value on each line.
function New-RunArgs($old) {
    $old = @($old | Where-Object { $_ } | ForEach-Object { $_.Trim() } |
        Where-Object { $_ })
    $answers = [ordered]@{
        '--server' = if ($Server) { $Server } else {
            Ask "Your server's name or IP address" (Option-Value $old '--server') }
        '--user' = if ($User) { $User } else {
            Ask 'Account name (empty: type it on the Vita)' (Option-Value $old '--user') }
        '--pass' = if ($Pass) { $Pass } else {
            Ask 'Password (empty: type it on the Vita)' (Option-Value $old '--pass') }
    }
    $new = @()
    foreach ($name in $answers.Keys) {
        if ($answers[$name]) { $new += @($name, $answers[$name]) }
    }
    $kept = @()
    for ($i = 0; $i -lt $old.Count; $i++) {
        if ($answers.Contains($old[$i])) { $i++; continue }
        if ($old[$i] -eq 'FFXI_D3D_WORKER=0') { continue }
        $kept += $old[$i]
    }
    foreach ($name in $Recommended.Keys) {
        if (-not ($kept -like "$name=*")) { $kept += "$name=$($Recommended[$name])" }
    }
    return $new + $kept
}

function Copy-Settings($app) {
    $ffxi = First-Existing @((Join-Path $Here 'ffxi.reg'),
        (Join-Path $Repo 'assets\ffxi.reg'))
    $vita = First-Existing @((Join-Path $Here 'vita.reg'))
    if (-not $ffxi -or -not $vita) { throw 'ffxi.reg or vita.reg is missing beside this script.' }

    $stage = Join-Path $env:TEMP ('xi-on-vita-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $stage | Out-Null
    try {
        Copy-Item -LiteralPath $ffxi (Join-Path $stage 'ffxi.reg')
        Copy-Item -LiteralPath $vita (Join-Path $stage 'vita.reg')
        $runArgs = Join-Path $app 'run.args'
        $old = if (Test-Path -LiteralPath $runArgs) { Get-Content -LiteralPath $runArgs } else { @() }
        $text = ((New-RunArgs $old) -join "`n") + "`n"
        [IO.File]::WriteAllText((Join-Path $stage 'run.args'), $text,
            (New-Object Text.UTF8Encoding $false))
        # /IS /IT: run.args is copied even when its size and time match.
        Robo $stage $app @('ffxi.reg', 'vita.reg', 'run.args', '/IS', '/IT')
    } finally {
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
}

function Copy-Vpk($root) {
    $vpk = First-Existing @((Join-Path $Here 'xi-on-anything.vpk'),
        (Join-Path $Repo 'build\vita\xi-on-anything.vpk'))
    if (-not $vpk) {
        Write-Host 'No xi-on-anything.vpk beside this script: the app is not copied.'
        Write-Host 'Build it (docs/platforms/vita-dev.md), put it here and run this again.'
        return $false
    }
    Robo (Split-Path $vpk -Parent) $root @('xi-on-anything.vpk', '/IS', '/IT')
    return $true
}

function Main {
    Write-Host 'XI on Vita: install to the memory card'
    Write-Host ''
    if (Test-Path -LiteralPath $Log) { Remove-Item -LiteralPath $Log }

    $root = Find-Card
    if ($root -match '^[A-Za-z]:?$') { $root = $root.Substring(0, 1) + ':\' }
    if (-not $root -or -not (Test-Path -LiteralPath $root)) {
        throw "${root}: not found. On the Vita, open VitaShell and press SELECT, then run this again."
    }
    $app = Join-Path $root $AppDir

    $source = if ($NoGame) { $null } else { Find-Game }
    New-Item -ItemType Directory -Force -Path $app | Out-Null

    Copy-Settings $app
    $hasVpk = Copy-Vpk $root
    if ($source) { Copy-Game $source $app }

    Write-Host ''
    Write-Host 'Done. Next:'
    Write-Host '  1. In Windows, use Safely Remove on the Vita''s drive.'
    Write-Host '  2. On the Vita, press Circle to leave USB mode.'
    if ($hasVpk) {
        Write-Host '  3. In VitaShell open ux0:, press Cross on xi-on-anything.vpk and install it.'
        Write-Host '  4. Start XI on Vita from the home screen.'
    }
}

try {
    Main
    exit 0
} catch {
    Write-Host ''
    Write-Host "Stopped: $($_.Exception.Message)"
    exit 1
}
