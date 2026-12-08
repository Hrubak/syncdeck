# Share preview for a migration (read-only).
# Params: sourceServer, sourceShareName, targetPath, shareName.
# Reads the old share's settings and share permissions, and the shares on this server that have
# the planned name or point at the target folder. Never creates, changes or removes a share.
# Rust (share.rs) decides what to grant and whether creating is allowed.
$p = $SyncdeckParams
$server = [string]$p.sourceServer
$srcName = [string]$p.sourceShareName
$target = ([string]$p.targetPath).Trim()
$name = ([string]$p.shareName).Trim()
$me = $env:COMPUTERNAME
function Get-ErrorText($err) { ($err.Exception.Message -split "`r?`n")[0] }
function Get-NormPath([string]$x) { if (-not $x) { return '' }; $x.Trim().TrimEnd('\').ToLowerInvariant() }
function Get-Right([string]$r) { switch ($r) { 'Full' { 'Full' } 'Change' { 'Change' } 'Read' { 'Read' } default { 'Custom' } } }

# The account's SID as resolved on THIS server, or $null.
function Get-LocalSid([string]$account) {
    try {
        if ($account -match '^S-1-\d') {
            $s = New-Object System.Security.Principal.SecurityIdentifier($account)
            $null = $s.Translate([System.Security.Principal.NTAccount])
            return $s.Value
        }
        return (New-Object System.Security.Principal.NTAccount($account)).Translate([System.Security.Principal.SecurityIdentifier]).Value
    } catch { return $null }
}

$elevated = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
$targetExists = ($target -match '^[A-Za-z]:\\') -and (Test-Path -LiteralPath $target -PathType Container)

# Quick TCP check so an unreachable server fails in seconds, not after long CIM timeouts.
function Test-Port([string]$h, [int]$port) {
    $c = New-Object System.Net.Sockets.TcpClient
    try { $ar = $c.BeginConnect($h, $port, $null, $null); return ($ar.AsyncWaitHandle.WaitOne(3000) -and $c.Connected) }
    catch { return $false } finally { $c.Close() }
}

# ---- The old share: settings and share permissions ----
$source = $null; $sourceAccess = @(); $sourceError = $null; $sourceMethod = $null
$isLocal = ($server -ieq $me) -or ($server -ieq 'localhost') -or ($env:USERDNSDOMAIN -and $server -ieq "$me.$env:USERDNSDOMAIN")
$cim = $null; $cimArgs = @{}; $cimError = $null
try {
    if (-not ($isLocal -or (Test-Port $server 445))) { throw "the server does not answer on SMB (TCP 445)" }
    if (-not $isLocal) {
        try { $cim = New-CimSession -ComputerName $server -OperationTimeoutSec 20 }
        catch {
            $cimError = Get-ErrorText $_
            if (Test-Port $server 135) {
                try { $cim = New-CimSession -ComputerName $server -SessionOption (New-CimSessionOption -Protocol Dcom) -OperationTimeoutSec 20; $cimError = $null }
                catch { $cimError = Get-ErrorText $_ }
            }
        }
        if (-not $cim) { throw "no WinRM or DCOM access ($cimError). Run Syncdeck as an account that is an administrator on $server." }
        $cimArgs.CimSession = $cim
    }
    try {
        # Windows Server 2012 and later: settings and access list.
        $s = Get-SmbShare -Name $srcName @cimArgs
        $source = [pscustomobject]@{
            name = $s.Name; path = $s.Path; description = $s.Description
            folderEnumerationMode = [string]$s.FolderEnumerationMode; cachingMode = [string]$s.CachingMode
        }
        foreach ($a in (Get-SmbShareAccess -Name $srcName @cimArgs)) {
            $acc = [string]$a.AccountName
            $sourceAccess += [pscustomobject]@{ account = $acc; sid = (Get-LocalSid $acc); right = (Get-Right ([string]$a.AccessRight)); allow = ([string]$a.AccessControlType -eq 'Allow') }
        }
        $sourceMethod = 'Get-SmbShare'
    } catch {
        # Older servers: Win32_Share and its security descriptor (no ABE or caching mode).
        $filter = "Name='" + $srcName.Replace("'", "''") + "'"
        $s = Get-CimInstance -ClassName Win32_Share -Filter $filter @cimArgs
        if (-not $s) { throw "Share '$srcName' was not found on $server" }
        $source = [pscustomobject]@{ name = $s.Name; path = $s.Path; description = $s.Description; folderEnumerationMode = $null; cachingMode = $null }
        $setting = Get-CimInstance -ClassName Win32_LogicalShareSecuritySetting -Filter $filter @cimArgs
        if ($setting) {
            $sd = (Invoke-CimMethod -InputObject $setting -MethodName GetSecurityDescriptor).Descriptor
            foreach ($ace in @($sd.DACL)) {
                $m = [int64]$ace.AccessMask
                $right = if ($m -eq 2032127) { 'Full' } elseif ($m -eq 1245631) { 'Change' } elseif ($m -eq 1179817) { 'Read' } else { 'Custom' }
                $t = $ace.Trustee
                $acc = if ($t.Domain -and $t.Name) { "$($t.Domain)\$($t.Name)" } elseif ($t.Name) { [string]$t.Name } else { [string]$t.SIDString }
                $sid = $null
                if ($t.SIDString) { $sid = Get-LocalSid ([string]$t.SIDString) }
                $sourceAccess += [pscustomobject]@{ account = $acc; sid = $sid; right = $right; allow = ($ace.AceType -eq 0) }
            }
        }
        $sourceMethod = 'Win32_Share'
    }
} catch {
    $sourceError = "Could not read the share $srcName on ${server}: " + (Get-ErrorText $_)
}
if ($cim) { Remove-CimSession $cim -ErrorAction SilentlyContinue }

# ---- Shares on this server with the planned name or on the target folder ----
$existing = @(); $existingError = $null
try {
    $tn = Get-NormPath $target
    $openPaths = $null
    try { $openPaths = @(Get-SmbOpenFile | ForEach-Object { Get-NormPath ([string]$_.Path) }) } catch { }
    foreach ($s in @(Get-SmbShare)) {
        $sp = Get-NormPath ([string]$s.Path)
        if (-not (($name -and $s.Name -ieq $name) -or ($tn -and $sp -eq $tn))) { continue }
        $acc = @()
        try {
            foreach ($a in (Get-SmbShareAccess -Name $s.Name)) {
                $an = [string]$a.AccountName
                $acc += [pscustomobject]@{ account = $an; sid = (Get-LocalSid $an); right = (Get-Right ([string]$a.AccessRight)); allow = ([string]$a.AccessControlType -eq 'Allow') }
            }
        } catch { }
        $open = $null
        if ($null -ne $openPaths -and $sp) { $open = @($openPaths | Where-Object { $_ -eq $sp -or $_.StartsWith($sp + '\') }).Count }
        $existing += [pscustomobject]@{
            name = $s.Name; path = $s.Path; description = $s.Description
            folderEnumerationMode = [string]$s.FolderEnumerationMode; cachingMode = [string]$s.CachingMode
            access = $acc; currentUsers = [int64]$s.CurrentUsers; openFiles = $open
        }
    }
} catch {
    $existingError = "Could not list the shares on ${me}: " + (Get-ErrorText $_)
}

[pscustomobject]@{
    computer      = $me
    elevated      = [bool]$elevated
    targetExists  = [bool]$targetExists
    source        = $source
    sourceMethod  = $sourceMethod
    sourceError   = $sourceError
    sourceAccess  = $sourceAccess
    existing      = $existing
    existingError = $existingError
} | ConvertTo-Json -Depth 5 -Compress
