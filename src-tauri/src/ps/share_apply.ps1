# Creates or removes ONE share on this server for a migration. share.rs runs it only after the
# user confirms a preview (create) or a rollback (remove) in the UI.
# Params:
#   mode create: name, path, description, folderEnumerationMode, cachingMode,
#                full, change, read (arrays of { account, sid })
#   mode remove: name, path (the share Syncdeck recorded when it created it)
# Writes only New-SmbShare (create) or Remove-SmbShare (remove): no NTFS, no other share.
# It checks again right before writing (elevated, name, path, in use) and stops on any doubt.
$p = $SyncdeckParams
$mode = [string]$p.mode
$name = ([string]$p.name).Trim()
$path = ([string]$p.path).Trim()
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$script:openFiles = $null
$script:currentUsers = $null
function Get-ErrorText($err) { ($err.Exception.Message -split "`r?`n")[0] }
function Get-NormPath([string]$x) { if (-not $x) { return '' }; $x.Trim().TrimEnd('\').ToLowerInvariant() }
function Out-Result([bool]$ok, [string]$code, [string]$msg) {
    [pscustomobject]@{ ok = $ok; code = $code; message = $msg; user = $user; currentUsers = $script:currentUsers; openFiles = $script:openFiles } | ConvertTo-Json -Depth 5 -Compress
    exit 0
}

$elevated = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $elevated) { Out-Result $false 'notElevated' 'Syncdeck is not running as administrator. Nothing was changed.' }
# Same rules as share.rs (validate_share_name, local path).
if ($name.Length -lt 1 -or $name.Length -gt 80 -or $name -match '[\\/\[\]:|<>+=;,?*"\x00-\x1f]' -or $name -eq '.' -or $name -eq '..') {
    Out-Result $false 'invalidInput' "Not a valid share name: $name. Nothing was changed."
}
if ($path -notmatch '^[A-Za-z]:\\') { Out-Result $false 'invalidInput' "Not a local folder path: $path. Nothing was changed." }

if ($mode -eq 'create') {
    if (-not (Test-Path -LiteralPath $path -PathType Container)) { Out-Result $false 'invalidInput' "The folder $path does not exist on this server. Nothing was created." }
    $all = @(Get-SmbShare)
    $same = $all | Where-Object { $_.Name -ieq $name } | Select-Object -First 1
    if ($same) { Out-Result $false 'exists' "A share named $name already exists on this server ($($same.Path)). Nothing was created." }
    $onPath = $all | Where-Object { (Get-NormPath ([string]$_.Path)) -eq (Get-NormPath $path) } | Select-Object -First 1
    if ($onPath) { Out-Result $false 'exists' "The folder $path is already shared as $($onPath.Name). Nothing was created." }

    $splat = @{ Name = $name; Path = $path; FolderEnumerationMode = [string]$p.folderEnumerationMode; CachingMode = [string]$p.cachingMode }
    if ($p.description) { $splat.Description = [string]$p.description }
    $param = @{ full = 'FullAccess'; change = 'ChangeAccess'; read = 'ReadAccess' }
    foreach ($k in 'full', 'change', 'read') {
        $names = @()
        foreach ($g in @($p.$k)) {
            if (-not $g) { continue }
            # Resolve by SID here, so built-in names work on any Windows language.
            $n = $null
            try { $n = (New-Object System.Security.Principal.SecurityIdentifier([string]$g.sid)).Translate([System.Security.Principal.NTAccount]).Value } catch { }
            if (-not $n) { Out-Result $false 'unresolved' "The account $($g.account) does not resolve on this server. Nothing was created." }
            $names += $n
        }
        if ($names.Count -gt 0) { $splat[$param[$k]] = [string[]]$names }
    }
    if (-not ($splat.FullAccess -or $splat.ChangeAccess -or $splat.ReadAccess)) { Out-Result $false 'invalidInput' 'No share permission to grant. Nothing was created.' }
    try { $null = New-SmbShare @splat }
    catch { Out-Result $false 'createFailed' ('New-SmbShare failed: ' + (Get-ErrorText $_)) }
    Out-Result $true $null "Created \\$env:COMPUTERNAME\$name on $path."
}

if ($mode -eq 'remove') {
    $s = $null
    try { $s = Get-SmbShare -Name $name } catch { }
    if (-not $s) { Out-Result $false 'notFound' "There is no share named $name on this server." }
    if ((Get-NormPath ([string]$s.Path)) -ne (Get-NormPath $path)) {
        Out-Result $false 'mismatch' "The share $name now points at $($s.Path), not $path as created by Syncdeck. Nothing was removed."
    }
    $script:currentUsers = [int64]$s.CurrentUsers
    $sp = Get-NormPath ([string]$s.Path)
    try { $script:openFiles = @(Get-SmbOpenFile | Where-Object { $op = Get-NormPath ([string]$_.Path); $op -eq $sp -or $op.StartsWith($sp + '\') }).Count }
    catch { Out-Result $false 'inUse' ('Could not read the open files, so the share was not removed: ' + (Get-ErrorText $_)) }
    if ($script:currentUsers -gt 0 -or $script:openFiles -gt 0) {
        Out-Result $false 'inUse' "The share $name is in use ($($script:currentUsers) connected user(s), $($script:openFiles) open file(s)). Nothing was removed."
    }
    try { Remove-SmbShare -Name $name -Force }
    catch { Out-Result $false 'removeFailed' ('Remove-SmbShare failed: ' + (Get-ErrorText $_)) }
    Out-Result $true $null "Removed \\$env:COMPUTERNAME\$name."
}

Out-Result $false 'invalidInput' "Unknown mode: $mode. Nothing was changed."
