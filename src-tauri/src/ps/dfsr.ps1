# DFS Replication health for a migration's target folder (read-only).
# Params: targetPath (folder on this server), oldServer (host from the source share UNC).
# Only Get-* cmdlets: never changes a replication group, folder, membership, connection or schedule.
# Fatal problems go in `error`; per-part problems (state, connection, backlog) in their own
# fields, so a partial report still shows. Rust interprets the raw facts (dfsr.rs).
$p = $SyncdeckParams
$target = ([string]$p.targetPath).Trim().TrimEnd('\')
$oldHost = ([string]$p.oldServer).Trim()
$me = $env:COMPUTERNAME
function Get-ErrorText($err) { ($err.Exception.Message -split "`r?`n")[0] }

# Quick TCP check so an unreachable server fails in seconds, not after long RPC timeouts.
function Test-Port([string]$h, [int]$port) {
    $c = New-Object System.Net.Sockets.TcpClient
    try { $ar = $c.BeginConnect($h, $port, $null, $null); return ($ar.AsyncWaitHandle.WaitOne(3000) -and $c.Connected) }
    catch { return $false } finally { $c.Close() }
}

$r = [ordered]@{
    computer = $me; oldServer = $oldHost; error = $null
    groupName = $null; folderName = $null; domain = $null; localPaths = @()
    members = @(); oldMember = $null; oldReachable = $null; serviceStatus = $null
    stateCode = $null; stateError = $null; connections = @(); backlog = @()
}
function Out-Report { [pscustomobject]$r | ConvertTo-Json -Depth 5 -Compress }
function Stop-Report([string]$code, [string]$msg) {
    $r.error = [pscustomobject]@{ code = $code; message = $msg }
    Out-Report
    exit 0
}

try { $r.serviceStatus = [string](Get-Service -Name DFSR).Status } catch { $r.serviceStatus = 'NotInstalled' }

if (-not (Get-Module -ListAvailable -Name DFSR)) {
    Stop-Report 'moduleMissing' 'The DFSR PowerShell module is not installed on this server. Install RSAT-DFS-Mgmt-Con (see the Prerequisites card).'
}
try { Import-Module DFSR } catch { Stop-Report 'moduleMissing' ('The DFSR PowerShell module could not be loaded: ' + (Get-ErrorText $_)) }

# ---- Find the replicated folder whose content path on this server is the target path ----
try { $mine = @(Get-DfsrMembership -ComputerName $me) }
catch { Stop-Report 'queryFailed' ("Could not read the DFS Replication memberships of ${me}: " + (Get-ErrorText $_)) }
$r.localPaths = @($mine | ForEach-Object { [string]$_.ContentPath } | Where-Object { $_ })
$hit = @($mine | Where-Object { ([string]$_.ContentPath).TrimEnd('\') -ieq $target }) | Select-Object -First 1
if (-not $hit) { Stop-Report 'noReplicatedFolder' "No replicated folder on $me has the content path $target." }

$g = [string]$hit.GroupName
$f = [string]$hit.FolderName
$r.groupName = $g; $r.folderName = $f; $r.domain = [string]$hit.GroupDomainName

try {
    foreach ($m in @(Get-DfsrMembership -GroupName $g | Where-Object { $_.FolderName -eq $f })) {
        $r.members += [pscustomobject]@{
            computer = [string]$m.ComputerName; contentPath = [string]$m.ContentPath
            enabled = [bool]$m.Enabled; readOnly = [bool]$m.ReadOnly; primaryMember = [bool]$m.PrimaryMember
        }
    }
} catch { Stop-Report 'queryFailed' ("Could not read the members of replication group ${g}: " + (Get-ErrorText $_)) }

# ---- This server's state for the folder (local WMI) ----
try {
    $info = Get-CimInstance -Namespace 'root\MicrosoftDFS' -ClassName DfsrReplicatedFolderInfo -OperationTimeoutSec 30 |
        Where-Object { $_.ReplicationGroupName -eq $g -and $_.ReplicatedFolderName -eq $f } | Select-Object -First 1
    if ($info) { $r.stateCode = [int]$info.State } else { $r.stateError = "The DFSR service on $me reports no state for this folder yet." }
} catch { $r.stateError = "Could not read the replication state on ${me}: " + (Get-ErrorText $_) }

# ---- Old server: member name, connections (AD), reachability, backlog both ways ----
$oldShort = ($oldHost -split '\.')[0]
$old = $r.members | Where-Object { (($_.computer -split '\.')[0]) -ieq $oldShort -and $_.computer -ine $me } | Select-Object -First 1
if ($old) {
    $on = $old.computer
    $r.oldMember = $on

    function Get-Conn([string]$src, [string]$dst) {
        $o = [ordered]@{ source = $src; destination = $dst; found = $false; enabled = $null; error = $null }
        try {
            $c = Get-DfsrConnection -GroupName $g -SourceComputerName $src -DestinationComputerName $dst | Select-Object -First 1
            if ($c) { $o.found = $true; $o.enabled = [bool]$c.Enabled }
        } catch { $o.error = Get-ErrorText $_ }
        [pscustomobject]$o
    }
    $r.connections = @((Get-Conn $on $me), (Get-Conn $me $on))

    $r.oldReachable = Test-Port $oldHost 135

    # Get-DfsrBacklog returns at most 100 records; the full count is only in its verbose
    # message: 'The replicated folder has a backlog of files. Replicated folder: "x". Count: N'.
    function Get-Backlog([string]$src, [string]$dst) {
        $o = [ordered]@{ source = $src; destination = $dst; verboseCount = $null; records = 0; sample = @(); error = $null }
        if (-not $r.oldReachable) { $o.error = "$oldHost does not answer on RPC (TCP 135): name, DNS or firewall."; return [pscustomobject]$o }
        try {
            $out = @(Get-DfsrBacklog -GroupName $g -FolderName $f -SourceComputerName $src -DestinationComputerName $dst -Verbose 4>&1)
            $recs = @($out | Where-Object { $_ -isnot [System.Management.Automation.VerboseRecord] })
            foreach ($v in @($out | Where-Object { $_ -is [System.Management.Automation.VerboseRecord] })) {
                if ($v.Message -match 'Count:\s*(\d+)') { $o.verboseCount = [int64]$Matches[1] }
            }
            $o.records = $recs.Count
            $o.sample = @($recs | Select-Object -First 10 | ForEach-Object { if ($_.FullPathName) { [string]$_.FullPathName } else { [string]$_.FileName } })
        } catch { $o.error = Get-ErrorText $_ }
        [pscustomobject]$o
    }
    $r.backlog = @((Get-Backlog $on $me), (Get-Backlog $me $on))
}

Out-Report
