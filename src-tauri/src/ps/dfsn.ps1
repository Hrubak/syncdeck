# DFS Namespace folder targets for a migration's namespace folder (read-only).
# Params: namespacePath (\\domain\root\folder); optional shareName (slice 8: the share a new
# target would point at).
# Only Get-* cmdlets: never changes a namespace, folder, target or share.
# For targets on this server it also reads the local share's path (Get-SmbShare), so Rust can
# check the target points at the migration's target folder. Rust interprets the raw facts (dfsn.rs).
# It is also the read-only preview for namespace changes (dfsn/switch.rs).
$p = $SyncdeckParams
$ns = ([string]$p.namespacePath).Trim().TrimEnd('\')
$me = $env:COMPUTERNAME
function Get-ErrorText($err) { ($err.Exception.Message -split "`r?`n")[0] }

$fqdn = $null
try { $fqdn = [string][System.Net.Dns]::GetHostEntry($me).HostName } catch { }
$planned = $null
$shareName = ([string]$p.shareName).Trim()
if ($shareName) {
    $planned = [ordered]@{ name = $shareName; path = $null; error = $null }
    try { $planned.path = [string](Get-SmbShare -Name $shareName).Path }
    catch { $planned.error = "No share $shareName on ${me}: " + (Get-ErrorText $_) }
    $planned = [pscustomobject]$planned
}

$r = [ordered]@{ computer = $me; computerFqdn = $fqdn; namespacePath = $ns; error = $null; folderState = $null; targets = @(); plannedShare = $planned }
function Out-Report { [pscustomobject]$r | ConvertTo-Json -Depth 5 -Compress }
function Stop-Report([string]$code, [string]$msg) {
    $r.error = [pscustomobject]@{ code = $code; message = $msg }
    Out-Report
    exit 0
}

if (-not (Get-Module -ListAvailable -Name DFSN)) {
    Stop-Report 'moduleMissing' 'The DFS Namespaces PowerShell module is not installed on this server. Install RSAT-DFS-Mgmt-Con (see the Prerequisites card).'
}
try { Import-Module DFSN } catch { Stop-Report 'moduleMissing' ('The DFSN PowerShell module could not be loaded: ' + (Get-ErrorText $_)) }

try { $folder = Get-DfsnFolder -Path $ns }
catch {
    $msg = Get-ErrorText $_
    $isRoot = $false
    try { if (Get-DfsnRoot -Path $ns) { $isRoot = $true } } catch { }
    if ($isRoot) { Stop-Report 'notAFolder' "$ns is a namespace root, not a folder. Set the migration's namespace path to the folder that points at the share." }
    Stop-Report 'queryFailed' ("Could not read the namespace folder ${ns}: " + $msg)
}
$r.folderState = [string]$folder.State

try { $targets = @(Get-DfsnFolderTarget -Path $ns) }
catch { Stop-Report 'queryFailed' ("Could not read the targets of ${ns}: " + (Get-ErrorText $_)) }

$meShort = $me.ToLowerInvariant()
foreach ($t in $targets) {
    $tp = [string]$t.TargetPath
    $o = [ordered]@{
        targetPath = $tp; state = [string]$t.State
        priorityClass = [string]$t.ReferralPriorityClass; priorityRank = $t.ReferralPriorityRank
        sharePath = $null; shareError = $null
    }
    # \\host\share[\sub]: read the share on this server only.
    $parts = @($tp.TrimStart('\') -split '\\' | Where-Object { $_ })
    if ($parts.Count -ge 2 -and (($parts[0] -split '\.')[0]).ToLowerInvariant() -eq $meShort) {
        try { $o.sharePath = [string](Get-SmbShare -Name $parts[1]).Path }
        catch { $o.shareError = "No share $($parts[1]) on ${me}: " + (Get-ErrorText $_) }
    }
    $r.targets += [pscustomobject]$o
}

Out-Report
