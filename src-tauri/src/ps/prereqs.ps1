# Prerequisites for the migration tools: DFSR, DFSN and GroupPolicy modules (read-only).
# Never installs anything; returns the line to run for whatever is missing.
$os = Get-CimInstance -ClassName Win32_OperatingSystem
# ProductType: 1 = workstation, 2 = domain controller, 3 = server
$isServer = $os.ProductType -ne 1

$want = @(
    @{ Name = 'DFSR';        Feature = 'RSAT-DFS-Mgmt-Con'; Capability = 'Rsat.FileServices.Tools~~~~0.0.1.0' },
    @{ Name = 'DFSN';        Feature = 'RSAT-DFS-Mgmt-Con'; Capability = 'Rsat.FileServices.Tools~~~~0.0.1.0' },
    @{ Name = 'GroupPolicy'; Feature = 'GPMC';              Capability = 'Rsat.GroupPolicy.Management.Tools~~~~0.0.1.0' }
)

$modules = @()
$missing = @()
foreach ($w in $want) {
    $m = Get-Module -ListAvailable -Name $w.Name | Sort-Object Version -Descending | Select-Object -First 1
    $version = $null
    if ($m) { $version = $m.Version.ToString() } else { $missing += $w }
    $modules += [pscustomobject]@{ name = $w.Name; installed = [bool]$m; version = $version }
}

$install = $null
if ($missing.Count -gt 0) {
    if ($isServer) {
        $features = $missing | ForEach-Object { $_.Feature } | Select-Object -Unique
        $install = 'Install-WindowsFeature ' + ($features -join ', ')
    } else {
        $caps = $missing | ForEach-Object { $_.Capability } | Select-Object -Unique
        $install = ($caps | ForEach-Object { "Add-WindowsCapability -Online -Name $_" }) -join '; '
    }
}

[pscustomobject]@{
    isServer       = $isServer
    osCaption      = $os.Caption
    modules        = $modules
    installCommand = $install
} | ConvertTo-Json -Depth 5 -Compress
