# Changes the folder targets of ONE DFS namespace folder for a migration. dfsn/switch.rs runs it
# only after the user confirms a change or an undo in the UI.
# Params:
#   mode addTarget:    namespacePath, targetPath (\\this server\share), state (Online/Offline),
#                      shareName, localPath (the share must point at this folder)
#   mode removeTarget: namespacePath, targetPath, expectedState (undo of an add)
#   mode setState:     namespacePath, host (every target must be on it),
#                      targets (array of { targetPath, from, to })
# Writes only New-DfsnFolderTarget, Remove-DfsnFolderTarget, or Set-DfsnFolderTarget with -State.
# Never: referral priority, namespace or folder settings, shares, NTFS, DFSR, other folders.
# It checks again right before writing and stops on any doubt. Runs only as the current account.
$p = $SyncdeckParams
$mode = [string]$p.mode
$ns = ([string]$p.namespacePath).Trim().TrimEnd('\')
$me = $env:COMPUTERNAME
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$script:done = @()
function Get-ErrorText($err) { ($err.Exception.Message -split "`r?`n")[0] }
function Get-NormPath([string]$x) { if (-not $x) { return '' }; $x.Trim().TrimEnd('\').ToLowerInvariant() }
function Get-Short([string]$h) { (($h.Trim() -split '\.')[0]).ToLowerInvariant() }
function Get-UncHost([string]$x) { $parts = @($x.Trim().TrimStart('\') -split '\\' | Where-Object { $_ }); if ($parts.Count -ge 2) { $parts[0] } else { '' } }
function Out-Result([bool]$ok, [string]$code, [string]$msg) {
    [pscustomobject]@{ ok = $ok; code = $code; message = $msg; user = $user; done = @($script:done) } | ConvertTo-Json -Depth 5 -Compress
    exit 0
}
# Access denied from AD or the namespace server: no rights on the namespace.
function Test-Denied($err) {
    if ($err.CategoryInfo.Category -eq 'PermissionDenied') { return $true }
    $e = $err.Exception
    while ($e) {
        if ($e -is [UnauthorizedAccessException] -or $e.HResult -eq -2147024891) { return $true }
        $e = $e.InnerException
    }
    return ($err.Exception.Message -match 'Access is denied|Access denied')
}
function Stop-Write($err, [string]$what, [string]$nothing) {
    if (Test-Denied $err) {
        Out-Result $false 'accessDenied' "Access denied: $user cannot change the namespace $ns. Run Syncdeck as an account with rights on the namespace (Domain Admins, or delegated management of this namespace). $nothing"
    }
    Out-Result $false 'writeFailed' ("$what failed: " + (Get-ErrorText $err) + " $nothing")
}

# Same shape rules as dfsn/switch.rs.
if ($ns -notmatch '^\\\\[^\\]+\\[^\\]+\\.+') { Out-Result $false 'invalidInput' "Not a namespace folder path: $ns. Nothing was changed." }
try { Import-Module DFSN } catch { Out-Result $false 'moduleMissing' ('The DFSN PowerShell module could not be loaded: ' + (Get-ErrorText $_) + ' Nothing was changed.') }
try { $null = Get-DfsnFolder -Path $ns }
catch { Out-Result $false 'queryFailed' ("Could not read the namespace folder ${ns}: " + (Get-ErrorText $_) + ' Nothing was changed.') }
try { $current = @(Get-DfsnFolderTarget -Path $ns) }
catch { Out-Result $false 'queryFailed' ("Could not read the targets of ${ns}: " + (Get-ErrorText $_) + ' Nothing was changed.') }
function Find-Target([string]$tp) { $current | Where-Object { (Get-NormPath ([string]$_.TargetPath)) -eq (Get-NormPath $tp) } | Select-Object -First 1 }
# Online targets left once the given paths are no longer online.
function Get-OnlineLeft([string[]]$without) {
    $skip = @($without | ForEach-Object { Get-NormPath $_ })
    @($current | Where-Object { ([string]$_.State) -eq 'Online' -and $skip -notcontains (Get-NormPath ([string]$_.TargetPath)) }).Count
}

if ($mode -eq 'addTarget') {
    $tp = ([string]$p.targetPath).Trim().TrimEnd('\')
    $state = [string]$p.state
    $shareName = ([string]$p.shareName).Trim()
    if ($state -ne 'Online' -and $state -ne 'Offline') { Out-Result $false 'invalidInput' "Unknown target state: $state. Nothing was changed." }
    $parts = @($tp.TrimStart('\') -split '\\' | Where-Object { $_ })
    if ($tp -notmatch '^\\\\[^\\]+\\[^\\]+$' -or $parts.Count -ne 2) { Out-Result $false 'invalidInput' "Not a target path like \\server\share: $tp. Nothing was changed." }
    if ((Get-Short $parts[0]) -ne (Get-Short $me)) { Out-Result $false 'invalidInput' "The new target $tp is not on this server ($me). Nothing was changed." }
    if ($parts[1] -ine $shareName) { Out-Result $false 'invalidInput' "The new target $tp does not use the share $shareName. Nothing was changed." }
    $share = $null
    try { $share = Get-SmbShare -Name $shareName } catch { }
    if (-not $share) { Out-Result $false 'shareMissing' "There is no share $shareName on $me. Nothing was changed." }
    if ((Get-NormPath ([string]$share.Path)) -ne (Get-NormPath ([string]$p.localPath))) {
        Out-Result $false 'shareMissing' "The share $shareName points at $($share.Path), not $($p.localPath). Nothing was changed."
    }
    $dup = $current | Where-Object {
        $tparts = @(([string]$_.TargetPath).TrimStart('\') -split '\\' | Where-Object { $_ })
        $tparts.Count -eq 2 -and (Get-Short $tparts[0]) -eq (Get-Short $me) -and $tparts[1] -ieq $shareName
    } | Select-Object -First 1
    if ($dup) { Out-Result $false 'exists' "$($dup.TargetPath) is already a target of $ns ($($dup.State)). Nothing was changed." }
    try { $null = New-DfsnFolderTarget -Path $ns -TargetPath $tp -State $state }
    catch { Stop-Write $_ 'New-DfsnFolderTarget' 'Nothing was changed.' }
    $script:done = @($tp)
    Out-Result $true $null "Added $tp to $ns ($state)."
}

if ($mode -eq 'removeTarget') {
    $tp = ([string]$p.targetPath).Trim().TrimEnd('\')
    if ((Get-Short (Get-UncHost $tp)) -ne (Get-Short $me)) { Out-Result $false 'invalidInput' "The target $tp is not on this server ($me). Nothing was changed." }
    $t = Find-Target $tp
    if (-not $t) { Out-Result $false 'notFound' "$tp is no longer a target of $ns." }
    if (([string]$t.State) -ne [string]$p.expectedState) {
        Out-Result $false 'mismatch' "$tp is now $($t.State), not $($p.expectedState) as Syncdeck left it. Nothing was changed."
    }
    if (([string]$t.State) -eq 'Online' -and (Get-OnlineLeft @($tp)) -lt 1) {
        Out-Result $false 'lastOnline' "$tp is the only Online target of $ns. Nothing was changed."
    }
    try { Remove-DfsnFolderTarget -Path $ns -TargetPath ([string]$t.TargetPath) -Confirm:$false }
    catch { Stop-Write $_ 'Remove-DfsnFolderTarget' 'Nothing was changed.' }
    $script:done = @($tp)
    Out-Result $true $null "Removed the target $tp from $ns."
}

if ($mode -eq 'setState') {
    $hostShort = Get-Short ([string]$p.host)
    $list = @($p.targets | Where-Object { $_ })
    if ($list.Count -lt 1 -or -not $hostShort) { Out-Result $false 'invalidInput' 'No target to change. Nothing was changed.' }
    # Check every target first: all or nothing before the first write.
    foreach ($x in $list) {
        $tp = ([string]$x.targetPath).Trim()
        if ((Get-Short (Get-UncHost $tp)) -ne $hostShort) { Out-Result $false 'invalidInput' "The target $tp is not on $($p.host). Nothing was changed." }
        if (@('Online', 'Offline') -notcontains [string]$x.to) { Out-Result $false 'invalidInput' "Unknown target state: $($x.to). Nothing was changed." }
        $t = Find-Target $tp
        if (-not $t) { Out-Result $false 'notFound' "$tp is no longer a target of $ns. Nothing was changed." }
        if (([string]$t.State) -ne [string]$x.from) { Out-Result $false 'mismatch' "$tp is now $($t.State), not $($x.from). Nothing was changed." }
    }
    $goingOffline = @($list | Where-Object { [string]$_.to -eq 'Offline' } | ForEach-Object { [string]$_.targetPath })
    if ($goingOffline.Count -gt 0 -and (Get-OnlineLeft $goingOffline) -lt 1) {
        Out-Result $false 'lastOnline' "That would leave $ns with no Online target. Nothing was changed."
    }
    foreach ($x in $list) {
        $t = Find-Target ([string]$x.targetPath)
        $nothing = if ($script:done.Count -gt 0) { 'The targets before it were changed (see the record).' } else { 'Nothing was changed.' }
        try { $null = Set-DfsnFolderTarget -Path $ns -TargetPath ([string]$t.TargetPath) -State ([string]$x.to) }
        catch { Stop-Write $_ 'Set-DfsnFolderTarget' $nothing }
        $script:done += [string]$x.targetPath
    }
    Out-Result $true $null "Set $($script:done.Count) target(s) of $ns."
}

Out-Result $false 'invalidInput' "Unknown mode: $mode. Nothing was changed."
