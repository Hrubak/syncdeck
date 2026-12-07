# robocopy output format notes (observed)

Environment: Windows 11 Pro 10.0.26300, robocopy.exe 10.0.26100.1, en-US locale, system OEM code page 437, non-elevated user.
Tree: C:\SyncTest\src (3.76 GB, 434 files, 67 dirs; built by scripts\make-test-tree.ps1), dst = partial copy with deltas, dst_pristine = reset source.
Base args on every run: `/BYTES /FP /NJH /UNICODE /R:1 /W:1`, plus the per-run args in the table below.
All `.out` files are raw stdout bytes captured through a redirected pipe (.NET `Process`, `RedirectStandardOutput`, `CreateNoWindow`, raw `BaseStream` copy; this is the closest match to a Rust `Command` with `Stdio::piped()`). Each has a sibling `.exit.txt` (ASCII, no newline). Where "src" is shown as `S:` below it is only abbreviation, the fixtures contain full paths.

## Fixture index (args beyond base, exit code)

| fixture | extra args | exit |
|---|---|---|
| preview_copy | `/E /L` | 3 |
| preview_mirror | `/MIR /L` | 3 |
| preview_filtered | `/MIR /L /XF *.dwl2 *.dwl *.tmp /XA:HS /XD .git ~snapshot` | 3 |
| preview_mirror_is_it | `/MIR /L /IS /IT` (shows Same and Tweaked) | 3 |
| preview_mirror_utf8 | as preview_mirror, run as `cmd /c chcp 65001 >nul & robocopy ...` | 3 |
| preview_mirror_unilog | as preview_mirror but without /UNICODE, with `/UNILOG:<file>`; `.unilog.out` is the log | 3 |
| preview_mirror_nounicode / _nounicode_utf8 | `/MIR /L`, no /UNICODE (second via chcp 65001; byte-identical size) | 3 |
| preview_mirror_unc | `/MIR /L` with src `\\localhost\C$\SyncTest\src` (worked non-elevated) | 3 |
| live_copy_st | `/E`, one source file exclusively locked | 11 |
| live_copy_st_utf8 / live_copy_st_unilog | same via chcp 65001 / via /UNILOG (no /UNICODE) | 11 |
| live_mirror_mt | `/MIR /MT:8`, locked file | 11 |
| live_mirror_mt_unilog | same with /UNILOG | 11 |
| live_copy_nounicode_st | `/E`, no /UNICODE, locked file | 11 |
| nonexistent_source | `/MIR /L`, src `C:\SyncTest\nonexistent_src` | 16 |
| live_copy_zb | `/E /ZB` non-elevated | 16 |

Exit code is the bit sum: 1 copied, 2 extras, 4 mismatches, 8 copy failures, 16 fatal. Observed: 3 = copied+extras (preview), 11 = 8+2+1 (locked file failed, others copied), 16 = fatal (nothing copied).

## 1. Encoding (the important surprise)

`/UNICODE` does NOT produce UTF-16 on redirected stdout here.

| mode | bytes |
|---|---|
| `/UNICODE`, stdout piped/redirected | `FF FE` BOM, then **8-bit text in the console output code page**, LF (`0A`) line ends |
| same, but parent console is CP 65001 (or run via `cmd /c chcp 65001`) | `FF FE` BOM, then **UTF-8**, LF line ends |
| no `/UNICODE` | no BOM, OEM code page bytes (CP437 here), CRLF line ends; `chcp 65001` has no effect |
| `/UNILOG:file` (no stdout listing) | file = real **UTF-16LE with BOM `FF FE`**, CRLF; stdout is only `\r\n Log File : <path>\r\n` (8-bit) |

So the BOM is misleading: it is written but the body is not UTF-16. Without a console (piped, hidden) the code page is the system OEM page and non-representable characters are lossy. With CP437:
- `Příliš žluťoučký kůň.txt` -> bytes `50 72 A1 6C 69 73 20 7A 6C 75 74 6F 75 63 6B 79 20 6B 75 6E 2E 74 78 74` ("Pr" 0xA1 "lis zlutoucky kun.txt": best-fit stripped, í is 0xA1)
- Japanese and emoji names -> literal `?` (`3F`) bytes, e.g. `rocket ?? launch.txt` (emoji = 2 `?`), `?????.txt`
- `Složka česká` -> `Slozka cesk` + 0xA0 (CP437 á)
With chcp 65001 the same name is `50 C5 99 C3 AD 6C 69 C5 A1 20 C5 BE ...` (UTF-8, lossless; verified for Czech/Japanese/emoji in preview_mirror_utf8).
Only `/UNILOG:` gives lossless output independent of code page. Progress `\r` percent text is also written into the unilog.

Line terminators in the `/UNICODE` pipe stream are mixed: robocopy's own lines end with bare `\n`; the Windows system message line after an ERROR ends with `\r\n`. Split on `\n` and strip a trailing `\r`; treat bare `\r` as a progress separator (below). First byte(s) of stream: `FF FE 0A` (BOM + empty first line); non-unicode: `0D 0A`.

Fatal errors (nonexistent source, missing privilege) are also `FF FE` + 8-bit text, no summary table, no listing.

## 2. Line layouts (tabs shown as `\t`; spaces literal)

Directory header (existing dir, count = files robocopy considers in that dir, number right-aligned in a 20-char field):
```
\t                  14\tC:\SyncTest\src\Projects\2024\ACME Tower\Docs\
\t                   0\tC:\SyncTest\src\
```
New Dir (also number right-aligned so label+number = 20 chars):
```
\t  New Dir          4\tC:\SyncTest\src\Unicode_new\
```
Extra dir (number is `-1`):
```
\t*EXTRA Dir        -1\tC:\SyncTest\dst\ExtraDir\
```
File lines: `\t` + 14-char label field + `\t\t` + size right-aligned width 8 (wider numbers overflow, no truncation; /BYTES gives plain integers) + `\t` + full path (/FP):
```
\t    New File  \t\t    4096\tC:\SyncTest\src\Unicode_new\Smith & Sons report (final) v2.txt
\t    Newer     \t\t  940459\tC:\SyncTest\src\Projects\2023\Delta Hall\CAD\file_0016.dwg
\t    Older     \t\t 1151432\tC:\SyncTest\src\Projects\2023\Delta Hall\Docs\file_0078.docx
\t    Changed   \t\t 1296188\tC:\SyncTest\src\Projects\2023\Delta Hall\Images\file_0139.jpg
\t    Tweaked   \t\t 1224430\tC:\SyncTest\src\Projects\2023\Delta Hall\Images\file_0379.jpg
\t    Same      \t\t1572864000\tC:\SyncTest\src\Large\big_a_1.5GB.bin
\t  *EXTRA File \t\t    3072\tC:\SyncTest\dst\ExtraDir\only_in_dst.txt
```
Label fields (14 chars): `    New File  `, `    Newer     `, `    Older     `, `    Changed   `, `    Tweaked   `, `    Same      `, `  *EXTRA File `.
Semantics observed: "Newer" = source newer than dest (dst file older, my "touch src newer" set); "Older" = source older than dest; "Changed" = size differs, same mtime; "Tweaked" = attribute-only difference (dst read-only), only listed with `/IT` (otherwise silently counted as Skipped); "Same" only listed with `/IS`. Identical files are not listed by default. Files/dirs excluded by /XF /XD /XA are not listed at all. Dir header lines for existing dirs are printed even when nothing in them differs.
Size shown is the source size, except `*EXTRA` which is the dst size. Paths are not truncated (a 340-char path is printed in full, no `\\?\` prefix). `*EXTRA` paths are under the dst root, other paths under the src root. UNC src prints `\\localhost\C$\SyncTest\src\...`.
With `/E` (no purge) extras are still listed as `*EXTRA` (informational). With live `/MIR` they keep the same `*EXTRA` label (no separate "deleted" wording).
With `/L` there are no progress lines and no Speed rows.

## 3. Progress percentages (single-threaded, live)

The file line is NOT terminated until the copy ends. Progress is appended on the same line using bare CR:
```
\t    New File  \t\t   51200\tC:\...\new_only_in_src.dat\r100%  \n
\t    Newer     \t\t 1647601\tC:\...\file_0136.dwg\r 63%  \r100%  \n
\t    New File  \t\t1572864000\tC:\...\big_b_1.5GB.bin\r  0.0%\r  0.1%\r  0.2%\r ... \r 99.9%\r100%  \n
```
- Small files: integer form `%3d%%` (e.g. ` 63%`), final `100%` followed by 2 spaces then `\n`; many show only `\r100%  \n`. Some intermediate values appear (` 91%`, ` 98%`).
- Large files (1.5 GB, 300 MB observed): one-decimal form `%5.1f%%` (`  0.0%`, ` 10.3%`), about 1500 updates for 1.5 GB (0.1% steps), 300 MB: 0.3% steps; final token is still `100%  ` then `\n`. Size threshold between decimal/integer mode not determined (1.6 MB integer, 300 MB decimal).
- Each update starts with `\r`; there is no backspace. The final `100%  ` has two trailing spaces; decimal tokens have none.
- A file that fails (ERROR) gets `\n` immediately after the path, no percent.
- Same layout inside `/UNILOG` file (UTF-16LE) but the line ends are `\r\n` (so `...100%  \r\n`).
- Dir header and `*EXTRA` lines carry no progress and end with a plain `\n`.

## 4. ERROR lines and retries (locked file, `/R:1 /W:1`, single-threaded; `\r\n` marked)
```
\t    New File  \t\t 5242880\tC:\SyncTest\src\Projects\2024\ACME Tower\CAD\locked_open.dwg\n
2026/12/07 12:39:13 ERROR 32 (0x00000020) Copying File C:\SyncTest\src\Projects\2024\ACME Tower\CAD\locked_open.dwg\n
The process cannot access the file because it is being used by another process.\r\n
Waiting 1 seconds... Retrying...\n
\t    New File  \t\t 5242880\tC:\SyncTest\src\Projects\2024\ACME Tower\CAD\locked_open.dwg\n      <- file line repeated per attempt
2026/12/07 12:39:14 ERROR 32 (0x00000020) Copying File C:\...\locked_open.dwg\n
The process cannot access the file because it is being used by another process.\r\n
\n
ERROR: RETRY LIMIT EXCEEDED.\n
\n
```
- ERROR line: `yyyy/MM/dd HH:mm:ss ERROR <decimal> (0x<8 hex>) <Operation> <path>`; Operation seen: `Copying File`, `Accessing Source Directory`. Timestamp is locale independent. Error code 32 = sharing violation. Message text is localized (system language).
- The ERROR line has no leading tab and begins with the 4-digit year.
- With `/R:1 /W:1` there are 2 attempts: 2 ERROR lines, 1 `Waiting 1 seconds... Retrying...` line, then one `ERROR: RETRY LIMIT EXCEEDED.` (not verified for other /R values).
- Fatal path error (nonexistent source), whole output:
```
\n
2026/12/07 12:39:37 ERROR 2 (0x00000002) Accessing Source Directory C:\SyncTest\nonexistent_src\n
The system cannot find the file specified.\r\n
```
(a malformed UNC source gave `ERROR 3 (0x00000003) Accessing Source Directory ...` / `The system cannot find the path specified.`). No summary table follows. Exit 16.
- `/ZB` without Backup privilege (non-elevated): exits 16 immediately, nothing copied, prints:
```
ERROR : You do not have the Backup and Restore Files user rights.\n
*****  You need these to perform Backup copies (/B or /ZB).\n
\n
       Simple Usage :: ROBOCOPY source destination /MIR\n
 ... (usage text, ends with a long line of spaces and `****  /MIR can DELETE files as well as copy them !`)
```
Note this form is `ERROR : ` with a space before the colon and no timestamp or code.

## 5. Differences with /MT:8 (live_mirror_mt)
- No percent progress per file: small files still show `\r100%  \n`, large files (1.5 GB, 300 MB) show no intermediate values; the 300 MB line has only `\r100%  `. Intermediate percentages that do appear (` 17%  \r 50%  \r 76%  \r100%  `) are attached to the wrong file line (an unrelated `*EXTRA File` line).
- Directory header lines for existing and New Dir lines are absent from the stream (only file lines and `*EXTRA Dir` lines).
- Order is non-deterministic and interleaved: `*EXTRA`, large file, `Changed`, Unicode files, `Newer`/`Older`, then the locked file appears in the middle, `New Project`, `LongPathNew` last. Files do not follow dir order.
- Retry text can be glued onto another file's line: `...long_file_new.txt\r100%  Waiting 1 seconds... Retrying...\n`.
- The ERROR block is `ERROR line`, message line (`\r\n`), blank line, with no `Waiting` line right after it. The retry attempt (repeated `New File` line plus second ERROR block) comes later, and `ERROR: RETRY LIMIT EXCEEDED.` (blank-line wrapped) is at the very end of the listing, just before the summary.
- Summary `Dirs` row is odd with /MT: `67 67 55 0 0 3` (Copied 67 > expected 12, Copied+Skipped > Total).

## 6. Summary table
Preceded by a blank line and a 78-dash line (`-` x 78) and another blank line. Example (live, single-threaded, `\n` omitted):
```
------------------------------------------------------------------------------

                Total     Copied    Skipped  Mismatch    FAILED    Extras
    Dirs :         67         12         55         0         0         2
   Files :        434         51        382         0         1         5
   Bytes : 3762159009 1915457148 1841458981         0   5242880     49152
   Times :    0:00:02    0:00:00                        0:00:01   0:00:00


   Speed :            2,082,018,639 Bytes/sec.
   Speed :              119,134.063 MegaBytes/min.
   Ended : Monday, December 7, 2026 12:39:14 PM

```
- Row labels are right-aligned to 8 chars + ` :`. Values are right-aligned columns, each normally 10 wide; **the column widths and the header spacing change when values are narrower** (in the /IS /IT preview: header `Total     Copied   Skipped  Mismatch    FAILED    Extras`, i.e. Skipped column 1 narrower). Parse by whitespace splitting the row, do not use fixed offsets.
- With /BYTES the Bytes row is plain integers (otherwise it uses `1.5 g` style units; not captured).
- Times row has only four values (Total, Copied, FAILED, Extras), blank Skipped and Mismatch columns, format `H:MM:SS`.
- `Speed` rows (two) appear only on live runs, after two blank lines, with thousands separators (`2,082,018,639`) and a 3-decimal MB/min value. Not present in `/L` runs.
- `Ended :` is locale formatted (`Monday, December 7, 2026 12:39:14 PM` en-US). Output ends with one blank line (`\n`).
- No `Started :` line because of /NJH (header also suppressed).
- Failed counts: FAILED column Files=1, Bytes=5242880 for the locked file; Copied counts exclude it.
- With `/L`, the "Copied" column shows what would be copied (preview_mirror: Dirs 67/12 copied/55 skipped/3 extras, Files 434/52/382/7 extras, Bytes 3762159009/1920700028/1841458981; live_copy_st copies 51 files because the locked one fails).
- Filtered run: excluded items are omitted from totals (Files Total 429 vs 434).

## 7. Other facts
- /UNICODE is only a console-encoding switch; a Rust parser must either read the bytes as the console code page, force UTF-8 (`chcp 65001` via cmd wrapper, still `FF FE` BOM to strip), or use `/UNILOG:file` and read UTF-16LE for exact names. Stdout under `/UNILOG` still gets a short `Log File :` line only, so progress must be read from the log file.
- UNC admin share `\\localhost\C$` worked non-elevated for the current user (local admin, filtered token); the stream is identical except paths.
- Long paths (>300 chars, up to 340 observed) are listed untruncated and copied successfully (no `\\?\` needed for robocopy).
- In preview_filtered no line mentions `.dwl`, `.dwl2`, `.tmp`, `.git`, `~snapshot` or the hidden/system files (those exist identically in dst, so they are not listed in the unfiltered runs either; their listing form was not captured as New File).
- Quirk: the Dir header number is the count of files in that source directory.
- Reset between runs: `robocopy dst_pristine dst /MIR /COPY:DAT /DCOPY:DAT` restored the delta exactly (the preview output was identical across runs).
