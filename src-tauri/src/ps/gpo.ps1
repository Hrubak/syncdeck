# Group Policy Preferences drive maps that may point at a migration's old server (read-only).
# Params: oldServer (host of the source share), namespacePath (optional namespace folder).
# Lists GPOs with Get-GPO -All, then reads each GPO's User\Preferences\Drives\Drives.xml straight
# from SYSVOL. Get-GPOReport (for links) runs only on GPOs with a candidate map, one GPO at a time.
# Only Get-* cmdlets and file reads: never changes a GPO, link or file.
# The candidate filter here is deliberately broad (old server's first DNS label, under the
# namespace folder, or a %VARIABLE%); Rust classifies the raw maps (gpo.rs).
$p = $SyncdeckParams
$old = ([string]$p.oldServer).Trim().ToLowerInvariant()
$oldShort = ($old -split '\.')[0]
$ns = ([string]$p.namespacePath).Trim().Replace('/', '\').TrimEnd('\').ToLowerInvariant()
$me = $env:COMPUTERNAME
function Get-ErrorText($err) { ($err.Exception.Message -split "`r?`n")[0] }

$r = [ordered]@{ computer = $me; domain = $null; error = $null; gpoCount = 0; driveGpoCount = 0; gpos = @() }
function Out-Report { [pscustomobject]$r | ConvertTo-Json -Depth 6 -Compress }
function Stop-Report([string]$code, [string]$msg) {
    $r.error = [pscustomobject]@{ code = $code; message = $msg }
    Out-Report
    exit 0
}

function Test-Candidate([string]$path) {
    $q = $path.Trim().Replace('/', '\').ToLowerInvariant()
    if ($q.Contains('%')) { return $true }
    if ($ns -and ($q.TrimEnd('\') -eq $ns -or $q.StartsWith($ns + '\'))) { return $true }
    $h = ($q.TrimStart('\') -split '\\')[0]
    return ($oldShort -and ($h -eq $old -or ($h -split '\.')[0] -eq $oldShort))
}

if (-not (Get-Module -ListAvailable -Name GroupPolicy)) {
    Stop-Report 'moduleMissing' 'The GroupPolicy PowerShell module is not installed on this server. Install GPMC (see the Prerequisites card).'
}
try { Import-Module GroupPolicy } catch { Stop-Report 'moduleMissing' ('The GroupPolicy PowerShell module could not be loaded: ' + (Get-ErrorText $_)) }

try { $gpos = @(Get-GPO -All) }
catch { Stop-Report 'queryFailed' ("Could not list the domain's GPOs: " + (Get-ErrorText $_)) }
$r.gpoCount = $gpos.Count

$domain = if ($gpos.Count -gt 0 -and $gpos[0].DomainName) { [string]$gpos[0].DomainName } else { [string]$env:USERDNSDOMAIN }
if (-not $domain) { Stop-Report 'queryFailed' 'Could not tell which domain the GPOs belong to.' }
$r.domain = $domain
$policies = "\\$domain\SYSVOL\$domain\Policies"
$reachable = $false
try { $reachable = Test-Path -LiteralPath $policies } catch { }
if (-not $reachable) { Stop-Report 'sysvolUnreachable' "Could not open $policies. Check that this server can reach a domain controller's SYSVOL share." }

foreach ($g in $gpos) {
    $file = "$policies\$($g.Id.ToString('B'))\User\Preferences\Drives\Drives.xml"
    $o = [ordered]@{ name = [string]$g.DisplayName; id = $g.Id.ToString(); status = [string]$g.GpoStatus; links = @(); linksError = $null; readError = $null; maps = @() }
    try {
        if (-not (Test-Path -LiteralPath $file)) { continue }
        $r.driveGpoCount++
        $x = New-Object System.Xml.XmlDocument
        $x.XmlResolver = $null
        $x.Load($file)
    }
    catch {
        $o.readError = "Could not read the drive maps of $($o.name): " + (Get-ErrorText $_)
        $r.gpos += [pscustomobject]$o
        continue
    }

    $candidate = $false
    foreach ($d in @($x.SelectNodes('//Drive'))) {
        $pr = $d.SelectSingleNode('Properties')
        if (-not $pr) { continue }
        # A Drive can sit in nested Collections: their disabled flag and filters apply to it too.
        $disabled = $false; $ilt = $false
        for ($n = $d; $n -is [System.Xml.XmlElement]; $n = $n.ParentNode) {
            if ($n.GetAttribute('disabled') -eq '1') { $disabled = $true }
            $f = $n.SelectSingleNode('Filters')
            if ($f -and $f.HasChildNodes) { $ilt = $true }
        }
        $path = [string]$pr.GetAttribute('path')
        $letter = if ($pr.GetAttribute('useLetter') -eq '0') { '' } else { [string]$pr.GetAttribute('letter') }
        $o.maps += [pscustomobject]@{
            uid = [string]$d.GetAttribute('uid'); letter = $letter; action = [string]$pr.GetAttribute('action')
            path = $path; label = [string]$pr.GetAttribute('label'); disabled = $disabled; itemLevelTargeting = $ilt
        }
        if (Test-Candidate $path) { $candidate = $true }
    }
    if (-not $candidate) { continue }

    try {
        [xml]$rep = Get-GPOReport -Guid $g.Id -ReportType Xml
        foreach ($l in @($rep.GPO.LinksTo)) {
            if (-not $l) { continue }
            $o.links += [pscustomobject]@{ somPath = [string]$l.SOMPath; somName = [string]$l.SOMName; enabled = ([string]$l.Enabled -eq 'true'); enforced = ([string]$l.NoOverride -eq 'true') }
        }
    }
    catch { $o.linksError = "Could not read the links of $($o.name): " + (Get-ErrorText $_) }
    $r.gpos += [pscustomobject]$o
}

Out-Report
