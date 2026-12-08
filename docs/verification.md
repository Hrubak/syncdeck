# Verify after copy

With **Verify after copy** turned on (job editor → Copy options; off by default), Syncdeck checks
every file it copied in a run once the copy is done. It hashes the file on both sides and compares
the hashes. Files that were already in sync, and so not copied, are not verified.

## What gets compared

| Destination | Source side | Destination side | Algorithm |
|---|---|---|---|
| Local or UNC folder (robocopy) | read the source file | read the destination file | xxh3-128 |
| SharePoint folder | read the local file | the hash SharePoint stores (`file.hashes.quickXorHash`) | QuickXorHash |

- **xxh3-128** is a fast non-cryptographic hash. It catches accidental corruption, such as bad
  disks, flaky NICs or a broken copy. It does not protect against tampering.
- **SharePoint** computes QuickXorHash itself for every file. Syncdeck computes the same hash
  locally and compares it with the value from the upload response. **Nothing is downloaded.**
  If SharePoint hasn't filled in the hash yet, Syncdeck asks for it once more. If it's still
  missing, the file is **skipped** and the run doesn't fail.
- **Office documents on SharePoint.** SharePoint can write its library properties into Word,
  Excel, PowerPoint and Visio files after they're uploaded ("property promotion"). The stored
  file then differs from the local one in size and hash, even though the upload was fine. In
  testing, a 902-byte `.docx` was stored as 8,383 bytes. When the hashes of such a file differ,
  Syncdeck reports it as **skipped**, not as a mismatch. If the hashes match, it counts as
  verified. Other file types are never rewritten this way and are compared strictly.

## Results

The run report gets a **Verification** card:

- **Verified:** the hashes match.
- **Mismatch:** the hashes differ, or the destination file is missing or can't be read. The run
  is marked **Failed**. Each file is listed in the **Mismatch** tab of the Actions list, with both
  hashes.
- **Skipped:** the file wasn't compared. A skip doesn't fail the run. Reasons:
  - SharePoint has no QuickXorHash for the file yet, even after one more request.
  - SharePoint rewrote an Office document after the upload (see above).
  - The source file changed after it was copied. Robocopy jobs that copy timestamps compare
    modified times, and SharePoint jobs compare the size. A robocopy job with **Copy attributes &
    timestamps** off can't tell a changed source from a bad copy, so it reports a **Mismatch**.
  - The source file can't be read any more, for example because it was deleted or locked.

The run log (**View log** in the run report) lists each mismatched or skipped file with the
reason, after the `Verified (…)` summary line.

During the run, the live view switches to **Verifying copied files…** after the copy finishes. It
shows a percentage, the bytes hashed, the hashing rate and the running counts.

## Performance cost

Verification runs after the copy, so it adds time to every run that copies data.

- **Local or UNC jobs** read every copied byte **twice more**: once from the source and once from
  the destination. The hash itself runs at several GB/s per core, so the disks and the network
  set the pace. Expect verification to take about as long as the copy, or longer when the
  destination is a share. Up to 4 files are hashed at once (fewer when the job's thread count is
  lower).
- **SharePoint jobs** read each uploaded file **once** locally and send no extra upload traffic.
  The only extra Graph request is the one re-fetch for a file whose hash was missing. For most
  jobs verification is much shorter than the upload.
- Average speed and the speed charts cover the copy only, not the verification.

## Caveat: the destination read can come from cache

Right after a copy, Windows can still hold the destination file's data in memory: its file cache
on a local disk, or the SMB client cache on a UNC share. The verification read may then come from
that cache instead of the disk or the NAS.

Verification then shows that the correct bytes were written to the destination, but not that the
disk or NAS stored them correctly. Silent corruption on the destination storage itself can go
unnoticed.

To check the stored data, read it back after the cache has been dropped, for example after a
reboot of the destination server or from another machine. Syncdeck doesn't verify files that are
already in sync, so this needs a separate tool.

## Turning it on

1. Open the job → **Edit** → **Copy options**.
2. Turn on **Verify after copy** and save.

Previews never verify, since they copy nothing. Scheduled runs verify like manual ones.
