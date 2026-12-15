# Refuses to go on when a build could fill the drive: less than
# KB_DISK_MIN_FREE_GB free on the drive that holds the target folder (default
# 50), or a target folder over KB_TARGET_MAX_GB (default 20). check.ps1 and
# remove-guards.ps1 call it before any build. The workflows set lower limits,
# because their runners have small drives.
# Usage: disk-check.ps1 [folder]. The default is the target folder in use.
param([string]$Folder = '')
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Folder) { $Folder = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' } }
$minText = if ($env:KB_DISK_MIN_FREE_GB) { $env:KB_DISK_MIN_FREE_GB } else { '50' }
$maxText = if ($env:KB_TARGET_MAX_GB) { $env:KB_TARGET_MAX_GB } else { '20' }
if ($minText -notmatch '^[0-9]{1,6}$' -or $maxText -notmatch '^[0-9]{1,6}$') {
    Write-Output "BAD DISK LIMIT: KB_DISK_MIN_FREE_GB=$minText KB_TARGET_MAX_GB=$maxText (need whole numbers of GB)"; exit 1
}
$minFree = [int]$minText; $maxSize = [int]$maxText
try {
    $path = [System.IO.Path]::GetFullPath([System.IO.Path]::Combine($repo, $Folder))
    $free = (New-Object System.IO.DriveInfo ([System.IO.Path]::GetPathRoot($path))).AvailableFreeSpace
    [long]$size = 0
    if ([System.IO.Directory]::Exists($path)) {
        # Plain .NET calls: Get-ChildItem takes minutes on a large target folder.
        $todo = New-Object System.Collections.Stack
        $todo.Push((New-Object System.IO.DirectoryInfo $path))
        while ($todo.Count -gt 0) {
            $dir = $todo.Pop()
            try {
                foreach ($i in $dir.EnumerateFileSystemInfos()) {
                    if ($i -is [System.IO.FileInfo]) { $size += $i.Length }
                    elseif (-not ($i.Attributes -band [System.IO.FileAttributes]::ReparsePoint)) { $todo.Push($i) }
                }
            } catch [System.IO.IOException] { } # a build removed it while this reads
        }
    }
} catch {
    Write-Output "DISK REFUSED: cannot measure $Folder ($($_.Exception.Message))"; exit 1
}
$freeGb = [math]::Floor($free / 1GB); $sizeGb = [math]::Floor($size / 1GB)
Write-Output "disk: $freeGb GB free (need $minFree), target folder $sizeGb GB (limit $maxSize): $path"
$bad = $false
if ($free -lt $minFree * 1GB) {
    Write-Output "DISK REFUSED: the drive of $path has $freeGb GB free, need $minFree. Free some space, or set CARGO_TARGET_DIR to a folder on another drive."; $bad = $true
}
if ($size -gt $maxSize * 1GB) {
    Write-Output "DISK REFUSED: the folder $path is over the limit of $maxSize GB. Run cargo clean."; $bad = $true
}
if ($bad) { exit 1 }
exit 0
