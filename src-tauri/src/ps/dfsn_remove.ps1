# Removes the old server's Offline folder targets from ONE DFS namespace folder for a migration,
# or re-adds them (undo). dfsn/switch.rs runs it only after the user confirms in the UI (slice 9).
# Kept apart from dfsn_apply.ps1 so each stays under the command-line limit.
# Params:
#   mode removeTargets: namespacePath, host (the old server, never this one),
#                       targets (array of { targetPath, priorityClass, priorityRank }); each must
#                       be Offline with exactly that referral priority
#   mode addTargets:    same params (undo of a removal): re-adds each target Offline with the
#                       recorded referral priority; none may exist yet
# Writes only Remove-DfsnFolderTarget, or New-DfsnFolderTarget -State Offline with the recorded
# referral priority. Never an Online target, a target on this or another server, namespace or
# folder settings, shares, NTFS, DFSR, other folders.
# It checks every target before the first write and stops on any doubt. Runs only as the
# current account.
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

if ($mode -ne 'removeTargets' -and $mode -ne 'addTargets') { Out-Result $false 'invalidInput' "Unknown mode: $mode. Nothing was changed." }
if ($ns -notmatch '^\\\\[^\\]+\\[^\\]+\\.+') { Out-Result $false 'invalidInput' "Not a namespace folder path: $ns. Nothing was changed." }
$hostShort = Get-Short ([string]$p.host)
$list = @($p.targets | Where-Object { $_ })
if ($list.Count -lt 1 -or -not $hostShort) { Out-Result $false 'invalidInput' 'No target to change. Nothing was changed.' }
if ($hostShort -eq (Get-Short $me)) { Out-Result $false 'invalidInput' "$($p.host) is this server, not the old one. Nothing was changed." }
try { Import-Module DFSN } catch { Out-Result $false 'moduleMissing' ('The DFSN PowerShell module could not be loaded: ' + (Get-ErrorText $_) + ' Nothing was changed.') }
try { $null = Get-DfsnFolder -Path $ns }
catch { Out-Result $false 'queryFailed' ("Could not read the namespace folder ${ns}: " + (Get-ErrorText $_) + ' Nothing was changed.') }
try { $current = @(Get-DfsnFolderTarget -Path $ns) }
catch { Out-Result $false 'queryFailed' ("Could not read the targets of ${ns}: " + (Get-ErrorText $_) + ' Nothing was changed.') }
function Find-Target([string]$tp) { $current | Where-Object { (Get-NormPath ([string]$_.TargetPath)) -eq (Get-NormPath $tp) } | Select-Object -First 1 }

# Check every target first: all or nothing before the first write.
$classes = @('globalhigh', 'sitecosthigh', 'sitecostnormal', 'sitecostlow', 'globallow')
foreach ($x in $list) {
    $tp = ([string]$x.targetPath).Trim()
    $class = [string]$x.priorityClass
    $rank = -1
    if ($null -ne $x.priorityRank) { try { $rank = [int]$x.priorityRank } catch { $rank = -1 } }
    if ((Get-Short (Get-UncHost $tp)) -ne $hostShort) { Out-Result $false 'invalidInput' "The target $tp is not on $($p.host). Nothing was changed." }
    if ($class -notmatch '^[A-Za-z_-]{1,32}$' -or $classes -notcontains ($class -replace '[^A-Za-z0-9]', '').ToLowerInvariant()) {
        Out-Result $false 'invalidInput' "Unknown referral priority class for ${tp}: $class. Nothing was changed."
    }
    if ($rank -lt 0 -or $rank -gt 31) { Out-Result $false 'invalidInput' "Unknown referral priority rank for ${tp}: $($x.priorityRank). Nothing was changed." }
    $t = Find-Target $tp
    if ($mode -eq 'removeTargets') {
        if (-not $t) { Out-Result $false 'notFound' "$tp is no longer a target of $ns. Nothing was changed." }
        if (([string]$t.State) -ne 'Offline') { Out-Result $false 'mismatch' "$tp is now $($t.State), not Offline. Nothing was changed." }
        if (([string]$t.ReferralPriorityClass) -ne $class -or [int]$t.ReferralPriorityRank -ne $rank) {
            Out-Result $false 'mismatch' "The referral priority of $tp changed since the preview. Nothing was changed."
        }
    } elseif ($t) {
        Out-Result $false 'exists' "$tp is already a target of $ns ($($t.State)). Nothing was changed."
    }
}
# Removing Offline targets never changes who is Online, but never touch a folder without one.
if ($mode -eq 'removeTargets' -and @($current | Where-Object { ([string]$_.State) -eq 'Online' }).Count -lt 1) {
    Out-Result $false 'lastOnline' "$ns has no Online target. Nothing was changed."
}

foreach ($x in $list) {
    $tp = ([string]$x.targetPath).Trim()
    $nothing = if ($script:done.Count -gt 0) { 'The targets before it were changed (see the record).' } else { 'Nothing was changed.' }
    if ($mode -eq 'removeTargets') {
        $t = Find-Target $tp
        try { Remove-DfsnFolderTarget -Path $ns -TargetPath ([string]$t.TargetPath) -Confirm:$false }
        catch { Stop-Write $_ 'Remove-DfsnFolderTarget' $nothing }
    } else {
        $class = [string]$x.priorityClass
        $rank = [int]$x.priorityRank
        try { $null = New-DfsnFolderTarget -Path $ns -TargetPath $tp -State Offline -ReferralPriorityClass $class -ReferralPriorityRank $rank }
        catch { Stop-Write $_ 'New-DfsnFolderTarget' $nothing }
    }
    $script:done += $tp
}
$verb = if ($mode -eq 'removeTargets') { 'Removed' } else { 'Added back (Offline)' }
Out-Result $true $null "$verb $($script:done.Count) target(s) of $ns."
