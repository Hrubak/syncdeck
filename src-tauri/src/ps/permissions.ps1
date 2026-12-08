# Share + NTFS permission report for a migration's source share (read-only).
# Params: path (UNC of the source folder), server, shareName, includeSubfolders, maxSubfolders.
# Never changes a share or an ACL. Errors are returned in the JSON (shareError, folderError) so a
# partial report still shows; only a broken script exits non-zero.
$p = $SyncdeckParams
$path = [string]$p.path
$server = [string]$p.server
$shareName = [string]$p.shareName
$maxSub = [int]$p.maxSubfolders
$SidType = [System.Security.Principal.SecurityIdentifier]

$partOfDomain = $false
try { $partOfDomain = [bool](Get-CimInstance -ClassName Win32_ComputerSystem).PartOfDomain } catch {}
$shortServer = ($server -split '\.')[0]
function Get-ErrorText($err) { ($err.Exception.Message -split "`r?`n")[0] }

# Quick TCP check so an unreachable server fails in seconds, not after long CIM/SMB timeouts.
function Test-Port([string]$h, [int]$port) {
    $c = New-Object System.Net.Sockets.TcpClient
    try { $ar = $c.BeginConnect($h, $port, $null, $null); return ($ar.AsyncWaitHandle.WaitOne(3000) -and $c.Connected) }
    catch { return $false } finally { $c.Close() }
}

$isLocal = ($server -ieq $env:COMPUTERNAME) -or ($server -ieq 'localhost') -or ($env:USERDNSDOMAIN -and $server -ieq "$env:COMPUTERNAME.$env:USERDNSDOMAIN")
$reachable = $isLocal -or (Test-Port $server 445)

# One CIM session to the source server (WinRM, else DCOM), used for the share and local accounts.
$cim = $null; $cimArgs = @{}; $cimError = $null
if ($reachable -and -not $isLocal) {
    try { $cim = New-CimSession -ComputerName $server -OperationTimeoutSec 20 }
    catch {
        $cimError = Get-ErrorText $_
        if (Test-Port $server 135) {
            try { $cim = New-CimSession -ComputerName $server -SessionOption (New-CimSessionOption -Protocol Dcom) -OperationTimeoutSec 20; $cimError = $null }
            catch { $cimError = Get-ErrorText $_ }
        }
    }
    if ($cim) { $cimArgs.CimSession = $cim }
}

# Local users and groups of the source server (SID -> name, class), loaded once and only when a
# SID is not found in AD. Running elsewhere, the old server's local SIDs do not translate.
$script:serverLocal = $null
function Get-ServerLocal {
    if ($null -ne $script:serverLocal) { return $script:serverLocal }
    $bySid = @{}; $byName = @{}
    if ($isLocal -or $cim) {
        foreach ($cls in 'Win32_UserAccount', 'Win32_Group') {
            try {
                foreach ($a in (Get-CimInstance -ClassName $cls -Filter 'LocalAccount=True' -OperationTimeoutSec 30 @cimArgs)) {
                    $entry = @{ name = "$shortServer\" + $a.Name; cls = $(if ($cls -eq 'Win32_Group') { 'group' } else { 'user' }); sid = $a.SID }
                    $bySid[$a.SID] = $entry
                    $byName[$entry.name.ToLower()] = $entry
                }
            } catch {}
        }
    }
    $script:serverLocal = @{ bySid = $bySid; byName = $byName }
    return $script:serverLocal
}

# Raw facts only; Rust classifies (domain group, user, local, orphaned, ...).
$cache = @{}
function Get-Principal([string]$sid, [string]$fallbackName) {
    if (-not $sid) { return [pscustomobject]@{ sid = $null; name = $fallbackName; adClass = $null; localClass = $null } }
    if ($cache.ContainsKey($sid)) { return $cache[$sid] }
    $name = $null; $adClass = $null; $localClass = $null
    try { $name = (New-Object System.Security.Principal.SecurityIdentifier($sid)).Translate([System.Security.Principal.NTAccount]).Value } catch {}
    if ($sid -like 'S-1-5-21-*') {
        if ($partOfDomain) {
            try {
                $e = [ADSI]"LDAP://<SID=$sid>"
                $oc = @($e.psbase.Properties['objectClass'])
                if ($oc -contains 'computer') { $adClass = 'computer' }
                elseif ($oc -contains 'group') { $adClass = 'group' }
                elseif ($oc -contains 'user') { $adClass = 'user' }
            } catch {}
        }
        if (-not $adClass) {
            $l = (Get-ServerLocal).bySid[$sid]
            if ($l) { $localClass = $l.cls; if (-not $name) { $name = $l.name } }
        }
    }
    if (-not $name) { $name = $fallbackName }
    $o = [pscustomobject]@{ sid = $sid; name = $name; adClass = $adClass; localClass = $localClass }
    $cache[$sid] = $o
    return $o
}

# Share permissions list names, not SIDs.
function Get-PrincipalByName([string]$name) {
    if ($name -match '^S-1-\d') { return Get-Principal $name $null }
    $sid = $null
    try { $sid = (New-Object System.Security.Principal.NTAccount($name)).Translate($SidType).Value } catch {}
    if (-not $sid -and $name -like "$shortServer\*") {
        $l = (Get-ServerLocal).byName[$name.ToLower()]
        if ($l) { $sid = $l.sid }
    }
    if ($sid) { return Get-Principal $sid $name }
    return Get-Principal $null $name
}

function Get-FolderAcl([string]$folder, [bool]$explicitOnly) {
    $acl = Get-Acl -LiteralPath $folder
    $owner = $null
    try { $owner = Get-Principal ($acl.GetOwner($SidType).Value) $null } catch {}
    $entries = @()
    foreach ($r in $acl.GetAccessRules($true, $true, $SidType)) {
        if ($explicitOnly -and $r.IsInherited) { continue }
        $entries += [pscustomobject]@{
            principal        = Get-Principal $r.IdentityReference.Value $null
            allow            = ($r.AccessControlType -eq 'Allow')
            mask             = [int64][int]$r.FileSystemRights
            inherited        = [bool]$r.IsInherited
            inheritanceFlags = [int]$r.InheritanceFlags
            propagationFlags = [int]$r.PropagationFlags
        }
    }
    [pscustomobject]@{ path = $folder; owner = $owner; protected = [bool]$acl.AreAccessRulesProtected; entries = $entries; error = $null }
}

# ---- Share definition and share permissions ----
$share = $null; $shareAccess = @(); $shareError = $null; $shareMethod = $null
try {
    if (-not $reachable) { throw "the server does not answer on SMB (TCP 445)" }
    if (-not $isLocal -and -not $cim) { throw "no WinRM or DCOM access ($cimError). Run Syncdeck as an account that is an administrator on $server." }
    try {
        # Windows Server 2012 and later.
        $s = Get-SmbShare -Name $shareName @cimArgs
        $share = [pscustomobject]@{ name = $s.Name; path = $s.Path; description = $s.Description }
        foreach ($a in (Get-SmbShareAccess -Name $shareName @cimArgs)) {
            $right = switch ([string]$a.AccessRight) { 'Full' { 'Full Control' } 'Change' { 'Change' } 'Read' { 'Read' } default { 'Custom' } }
            $shareAccess += [pscustomobject]@{ principal = Get-PrincipalByName ([string]$a.AccountName); allow = ([string]$a.AccessControlType -eq 'Allow'); right = $right }
        }
        $shareMethod = 'Get-SmbShare'
    } catch {
        # Older servers have no SMB share CIM class: Win32_Share and its security descriptor.
        $filter = "Name='" + $shareName.Replace("'", "''") + "'"
        $s = Get-CimInstance -ClassName Win32_Share -Filter $filter @cimArgs
        if (-not $s) { throw "Share '$shareName' was not found on $server" }
        $share = [pscustomobject]@{ name = $s.Name; path = $s.Path; description = $s.Description }
        $setting = Get-CimInstance -ClassName Win32_LogicalShareSecuritySetting -Filter $filter @cimArgs
        if ($setting) {
            $sd = (Invoke-CimMethod -InputObject $setting -MethodName GetSecurityDescriptor).Descriptor
            foreach ($ace in @($sd.DACL)) {
                $m = [int64]$ace.AccessMask
                $right = if ($m -eq 2032127) { 'Full Control' } elseif ($m -eq 1245631) { 'Change' } elseif ($m -eq 1179817) { 'Read' } else { 'Custom' }
                $shareAccess += [pscustomobject]@{ principal = Get-Principal ([string]$ace.Trustee.SIDString) ([string]$ace.Trustee.Name); allow = ($ace.AceType -eq 0); right = $right }
            }
        }
        $shareMethod = 'Win32_Share'
    }
} catch {
    $shareError = "Could not read the share definition from ${server}: " + (Get-ErrorText $_)
}

# ---- NTFS on the source folder ----
$folder = $null; $folderError = $null
$subfolders = @(); $scanned = 0; $truncated = $false
if (-not $reachable) {
    $folderError = "The source folder $path is not reachable: $server does not answer on SMB (TCP 445)."
} elseif (-not (Test-Path -LiteralPath $path -PathType Container)) {
    $folderError = "The source folder $path is not reachable or you have no access to it."
} else {
    try { $folder = Get-FolderAcl $path $false }
    catch { $folderError = "Could not read permissions on ${path}: " + (Get-ErrorText $_) }

    if ($p.includeSubfolders) {
        try {
            $dirs = @(Get-ChildItem -LiteralPath $path -Directory -Force | Where-Object { $_.Name -ne 'DfsrPrivate' })
            if ($dirs.Count -gt $maxSub) { $truncated = $true; $dirs = $dirs | Select-Object -First $maxSub }
            foreach ($d in $dirs) {
                $scanned++
                try {
                    $f = Get-FolderAcl $d.FullName $true
                    # Only folders that differ from what they inherit.
                    if ($f.protected -or $f.entries.Count -gt 0) { $subfolders += $f }
                } catch {
                    $subfolders += [pscustomobject]@{ path = $d.FullName; owner = $null; protected = $false; entries = @(); error = (Get-ErrorText $_) }
                }
            }
        } catch {
            $folderError = "Could not list subfolders of ${path}: " + (Get-ErrorText $_)
        }
    }
}

if ($cim) { Remove-CimSession $cim -ErrorAction SilentlyContinue }

[pscustomobject]@{
    server              = $server
    shareName           = $shareName
    share               = $share
    shareMethod         = $shareMethod
    shareAccess         = $shareAccess
    shareError          = $shareError
    folder              = $folder
    folderError         = $folderError
    includeSubfolders   = [bool]$p.includeSubfolders
    subfolders          = $subfolders
    subfoldersScanned   = $scanned
    subfoldersTruncated = $truncated
} | ConvertTo-Json -Depth 6 -Compress
