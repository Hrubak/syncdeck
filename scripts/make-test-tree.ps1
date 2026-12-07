# Builds C:\SyncTest (src, dst, dst_pristine) for robocopy fixture capture.
# Wipes and recreates C:\SyncTest. ASCII-only source: unicode names built from \u escapes.
param(
  [string]$Root = 'C:\SyncTest',
  [long]$LargeBytes = 1500MB,
  [long]$MediumBytes = 300MB,
  [int]$SmallFiles = 400
)
$ErrorActionPreference = 'Stop'
$rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
$rand = New-Object System.Random 12345

function U([string]$s) {
  [regex]::Replace($s, '\\u([0-9A-Fa-f]{4})', { param($m) [string][char][Convert]::ToInt32($m.Groups[1].Value, 16) })
}
function LongP([string]$p) { if ($p.StartsWith('\\?\')) { $p } else { '\\?\' + $p } }
function New-Dir([string]$p) { [void][System.IO.Directory]::CreateDirectory((LongP $p)) }
function New-RandFile([string]$p, [int]$size) {
  New-Dir (Split-Path -Parent $p)
  $b = New-Object byte[] $size
  $rng.GetBytes($b)
  [System.IO.File]::WriteAllBytes((LongP $p), $b)
}
function New-SizedFile([string]$p, [long]$size) {
  New-Dir (Split-Path -Parent $p)
  $fs = [System.IO.File]::Open((LongP $p), 'Create', 'Write', 'None')
  try { $fs.SetLength($size) } finally { $fs.Dispose() }
}
function Set-Time([string]$p, [datetime]$t) { [System.IO.File]::SetLastWriteTime((LongP $p), $t) }

# ---- wipe ----
if (Test-Path $Root) {
  $empty = Join-Path $env:TEMP 'syncempty'
  New-Item -ItemType Directory -Force $empty | Out-Null
  foreach ($d in 'src','dst','dst_pristine') {
    if (Test-Path "$Root\$d") {
      robocopy $empty "$Root\$d" /MIR /NFL /NDL /NJH /NJS /NP | Out-Null
    }
  }
  cmd /c "rd /s /q `"\\?\$Root`"" 2>$null
  Remove-Item $empty -Force -ErrorAction SilentlyContinue
}
$src = "$Root\src"; $dst = "$Root\dst"; $pri = "$Root\dst_pristine"
New-Dir $src; New-Dir $dst

# ---- project-style small files ----
$base = [datetime]'2024-06-01T10:00:00'
$projects = @(
  @('2024','ACME Tower'), @('2024','Beta Plaza'), @('2024','Gamma Bridge'),
  @('2023','Delta Hall'), @('2023','Epsilon Park'), @('2025','Zeta Works')
)
$sub = [ordered]@{ 'Revit'='rvt'; 'CAD'='dwg'; 'PDF'='pdf'; 'Docs'='docx'; 'Images'='jpg' }
$n = 0
while ($n -lt $SmallFiles) {
  foreach ($pr in $projects) {
    foreach ($s in $sub.Keys) {
      if ($n -ge $SmallFiles) { break }
      $size = 1024 + $rand.Next(0, 2MB)
      if ($rand.Next(0,4) -eq 0) { $size = 1024 + $rand.Next(0, 20KB) }
      $f = "$src\Projects\$($pr[0])\$($pr[1])\$s\file_$('{0:D4}' -f $n).$($sub[$s])"
      New-RandFile $f $size
      Set-Time $f $base.AddHours($n)
      $n++
    }
  }
}

# ---- named special files ----
$acme = "$src\Projects\2024\ACME Tower"
New-RandFile "$acme\CAD\locked_open.dwg" 5MB          # lock target for live runs
New-RandFile "$acme\CAD\new_only_in_src.dat" 50KB
New-RandFile "$acme\Revit\new_only_in_src2.dat" 70KB
New-RandFile "$acme\CAD\drawing1.dwl2" 1KB
New-RandFile "$acme\CAD\drawing1.dwl" 1KB
New-RandFile "$acme\CAD\scratch.tmp" 2KB
New-RandFile "$acme\Revit\model.rvt.tmp" 3KB
New-RandFile "$acme\PDF\hidden_note.txt" 2KB
New-RandFile "$acme\PDF\system_file.sys" 2KB
(Get-Item (LongP "$acme\PDF\hidden_note.txt") -Force).Attributes = 'Hidden,Archive'
(Get-Item (LongP "$acme\PDF\system_file.sys") -Force).Attributes = 'System,Archive'
New-RandFile "$src\Projects\2024\hidden_dir_file.txt" 1KB
# unicode names
New-RandFile (U "$src\Unicode\P\u0159\u00edli\u0161 \u017elu\u0165ou\u010dk\u00fd k\u016f\u0148.txt") 4KB
New-RandFile (U "$src\Unicode\\u30c6\u30b9\u30c8\u6587\u66f8.txt") 4KB
New-RandFile (U "$src\Unicode\rocket \uD83D\uDE80 launch.txt") 4KB
New-RandFile "$src\Unicode\Smith & Sons report (final) v2.txt" 4KB
New-RandFile (U "$src\Unicode\Slo\u017eka \u010desk\u00e1\\u00daprava \u00e1\u010d.docx") 4KB
New-RandFile (U "$src\Unicode\\u65e5\u672c\u8a9e\u30d5\u30a9\u30eb\u30c0\\u30d5\u30a1\u30a4\u30eb.txt") 4KB
# same unicode names, but only in src (New Dir / New File lines)
Copy-Item -LiteralPath "$src\Unicode" -Destination "$src\Unicode_new" -Recurse
# exclusion-test dirs
New-RandFile "$src\Projects\2024\Beta Plaza\.git\HEAD" 1KB
New-RandFile "$src\Projects\2024\Beta Plaza\.git\config" 1KB
New-RandFile "$src\Projects\2024\Beta Plaza\.git\objects\ab\cdef0123" 2KB
New-RandFile "$src\Projects\2024\Beta Plaza\~snapshot\snap1.bin" 10KB
New-RandFile "$src\Projects\2024\Beta Plaza\~snapshot\snap2.bin" 10KB
# new dir only in src
New-RandFile "$src\Projects\2025\New Project\Revit\a.rvt" 30KB
New-RandFile "$src\Projects\2025\New Project\CAD\b.dwg" 30KB
# long paths (>300 chars). One tree copied to dst, one not.
$seg = 'very_long_directory_name_segment_for_path_length_testing_'
$lp1 = "$src\LongPath\" + ((1..5 | ForEach-Object { $seg + $_ }) -join '\')
$lp2 = "$src\LongPathNew\" + ((1..5 | ForEach-Object { $seg + $_ }) -join '\')
New-RandFile "$lp1\long_file_in_both.txt" 8KB
New-RandFile "$lp2\long_file_new.txt" 8KB
Write-Host ("long path length: " + ("$lp2\long_file_new.txt").Length)

# large files
New-SizedFile "$src\Large\big_a_1.5GB.bin" $LargeBytes
New-SizedFile "$src\Large\big_b_1.5GB.bin" $LargeBytes
New-SizedFile "$src\Large\medium_300MB.bin" $MediumBytes
foreach ($f in 'big_a_1.5GB.bin','big_b_1.5GB.bin','medium_300MB.bin') { Set-Time "$src\Large\$f" ([datetime]'2024-07-01T12:00:00') }

# ---- dst pre-state: partial copy ----
robocopy $src $dst /E /COPY:DAT /DCOPY:DAT /R:0 /W:0 /NFL /NDL /NJH /NJS /NP `
  /XF locked_open.dwg new_only_in_src.dat new_only_in_src2.dat big_b_1.5GB.bin medium_300MB.bin long_file_new.txt `
  /XD "$src\Projects\2025\New Project" "$src\LongPathNew" "$src\Unicode_new" | Out-Null

# medium: present in dst with different size (Changed)
New-SizedFile "$dst\Large\medium_300MB.bin" 100MB
Set-Time "$dst\Large\medium_300MB.bin" ([datetime]'2024-07-01T12:00:00')

function Dst-Of($f) { $f.FullName.Replace($src, $dst) }
$cand = @(Get-ChildItem "$src\Projects" -Recurse -File -Force | Where-Object { $_.Name -like 'file_*' } |
  Sort-Object FullName | Where-Object { Test-Path -LiteralPath (LongP (Dst-Of $_)) })
# Older in dst (src newer): 15 files
$cand[0..14] | ForEach-Object { Set-Time $_.FullName ([datetime]'2025-01-15T09:00:00') }
# Newer in dst (src older): 15 files
$cand[15..29] | ForEach-Object { Set-Time (Dst-Of $_) ([datetime]'2026-02-01T09:00:00') }
# Changed: 8 files, size differs, same timestamp
$cand[30..37] | ForEach-Object {
  $d = Dst-Of $_; $t = $_.LastWriteTime
  [System.IO.File]::WriteAllBytes((LongP $d), (New-Object byte[] ($_.Length + 123)))
  Set-Time $d $t
}
# Tweaked: 3 files, attribute-only difference (dst readonly)
$cand[38..40] | ForEach-Object { (Get-Item -LiteralPath (LongP (Dst-Of $_)) -Force).IsReadOnly = $true }
# Extra files and dirs only in dst
New-RandFile "$dst\Projects\2024\ACME Tower\CAD\extra_in_dst.dwg" 20KB
New-RandFile "$dst\Projects\2024\ACME Tower\CAD\extra_in_dst.tmp" 2KB
New-RandFile "$dst\Projects\2023\Delta Hall\Docs\extra_in_dst2.docx" 20KB
New-RandFile (U "$dst\Projects\2024\Gamma Bridge\PDF\extra \u010desk\u00fd soubor.pdf") 5KB
New-RandFile "$dst\ExtraDir\only_in_dst.txt" 3KB
New-RandFile "$dst\ExtraDir\Nested\only_in_dst2.txt" 3KB
New-Dir "$dst\ExtraDirEmpty"
New-RandFile "$dst\Projects\2024\Beta Plaza\.git\extra_git_file" 1KB

# ---- pristine copy of dst ----
robocopy $dst $pri /MIR /COPY:DAT /DCOPY:DAT /R:0 /W:0 /NFL /NDL /NJH /NJS /NP | Out-Null
Write-Host "Done."
