# Tries the Windows tray code on a machine with no disc drive.
#
# Windows shows an opened disc image (.iso) as a disc drive. So this makes a
# small image, opens it, asks rox-cli to open the tray of the drive it became,
# and checks that the disc is gone from that drive: Windows either takes the
# image out or leaves the drive empty. It also checks that a drive that is not
# a disc drive is refused.
#
# Usage: windows-tray.ps1 <path to rox-cli.exe>
param([Parameter(Mandatory = $true)][string]$Cli)

$ErrorActionPreference = 'Stop'

$Cli = (Resolve-Path $Cli).Path
$temp = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { $env:TEMP }
$work = Join-Path $temp 'rox-tray'
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
New-Item -ItemType Directory -Path (Join-Path $work 'disc'), (Join-Path $work 'config') | Out-Null
Set-Content -Path (Join-Path $work 'disc\README.txt') -Value 'A pretend disc for trying the tray.'
$iso = Join-Path $work 'disc.iso'
$settings = Join-Path $work 'config\settings.json'

# Run rox-cli and return what it printed, with its exit code in $LASTEXITCODE.
# What it writes to the error stream comes back as text too: left alone,
# Windows PowerShell would stop the script at the first line of it.
function Invoke-Cli([string[]]$Arguments) {
    $ErrorActionPreference = 'Continue'
    & $Cli --settings $settings @Arguments 2>&1 | ForEach-Object { "$_" }
}

# Write the image with Windows's own disc-writing library. Its result is a
# stream that only compiled code can read from.
Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;

public static class DiscImage
{
    public static void Save(object image, string path)
    {
        IStream stream = (IStream)image;
        IntPtr count = Marshal.AllocHGlobal(sizeof(int));
        try
        {
            using (FileStream file = File.Create(path))
            {
                byte[] block = new byte[65536];
                while (true)
                {
                    stream.Read(block, block.Length, count);
                    int read = Marshal.ReadInt32(count);
                    if (read == 0) break;
                    file.Write(block, 0, read);
                }
            }
        }
        finally
        {
            Marshal.FreeHGlobal(count);
        }
    }
}
'@
$image = New-Object -ComObject IMAPI2FS.MsftFileSystemImage
$image.FileSystemsToCreate = 3   # ISO 9660 with Joliet names
$image.VolumeName = 'ROXTRAY'
$image.Root.AddTree((Join-Path $work 'disc'), $false)
[DiscImage]::Save($image.CreateResultImage().ImageStream, $iso)
Write-Host "Made a disc image of $((Get-Item $iso).Length) bytes."

function Test-Attached { [bool](Get-DiskImage -ImagePath $iso).Attached }

try {
    Mount-DiskImage -ImagePath $iso | Out-Null
    $letter = $null
    foreach ($attempt in 1..20) {
        $letter = (Get-DiskImage -ImagePath $iso | Get-Volume).DriveLetter
        if ($letter) { break }
        Start-Sleep -Milliseconds 500
    }
    if (-not $letter) { throw 'Windows gave the disc image no drive letter.' }
    $drive = "${letter}:"
    Write-Host "The image is disc drive $drive."

    Invoke-Cli 'legal', '--accept' | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'rox-cli could not record the legal notice as accepted.' }

    # A drive that is not a disc drive must be refused and left alone.
    $said = Invoke-Cli 'eject', '--device', $env:SystemDrive | Out-String
    if ($LASTEXITCODE -eq 0) { throw "rox-cli agreed to eject $env:SystemDrive, which is not a disc drive." }
    if ($said -notmatch 'is not a disc drive') { throw "rox-cli refused $env:SystemDrive for another reason:`n$said" }
    Write-Host "ok   $env:SystemDrive is refused: it is not a disc drive"

    # So must something that is not a drive at all.
    $said = Invoke-Cli 'eject', '--device', 'nonsense' | Out-String
    if ($LASTEXITCODE -eq 0) { throw 'rox-cli agreed to eject a drive called "nonsense".' }
    if ($said -notmatch 'is not the letter of a drive') { throw "rox-cli refused `"nonsense`" for another reason:`n$said" }
    Write-Host 'ok   a name that is not a drive letter is refused'

    $onDisc = "${drive}\README.txt"
    if (-not (Test-Path $onDisc)) { throw "The disc in $drive cannot be read before the tray is asked to open." }

    # The real thing: the disc must be gone from the drive afterwards.
    $said = Invoke-Cli 'eject', '--device', $drive | Out-String
    if ($LASTEXITCODE -ne 0) { throw "rox-cli could not open the tray of ${drive}:`n$said" }
    $gone = $false
    foreach ($attempt in 1..20) {
        $gone = (-not (Test-Attached)) -or (-not (Test-Path $onDisc))
        if ($gone) { break }
        Start-Sleep -Milliseconds 500
    }
    if (-not $gone) { throw "rox-cli said the tray of $drive opened, but the disc is still in it and readable." }
    if (Test-Attached) {
        Write-Host "ok   the tray of $drive opened: the drive is empty (Windows kept the image attached)"
    } else {
        Write-Host "ok   the tray of $drive opened: Windows took the disc image out"
    }
}
finally {
    if (Test-Attached) { Dismount-DiskImage -ImagePath $iso | Out-Null }
}

# Every failure above throws. Without this, the exit code of the last rox-cli
# run, one that was meant to be refused, would become the script's.
exit 0
