//! Parser tests against real robocopy output captured from C:\SyncTest
//! (see tests/fixtures/FORMAT_NOTES.md and scripts/make-test-tree.ps1).

use std::collections::HashSet;

use syncdeck_lib::engine::robocopy::parser::{decode_stdout, Parser, Utf16Decoder};
use syncdeck_lib::engine::EngineEvent;
use syncdeck_lib::model::{ActionClass, Totals};

const SRC: &str = r"C:\SyncTest\src";
const DST: &str = r"C:\SyncTest\dst";

fn fixture(name: &str) -> Vec<u8> {
    let p = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&p).unwrap_or_else(|e| panic!("{p}: {e}"))
}

fn exit_code(name: &str) -> i32 {
    String::from_utf8(fixture(&format!("{name}.exit.txt"))).unwrap().trim().parse().unwrap()
}

fn unilog(name: &str) -> String {
    Utf16Decoder::default().decode(&fixture(&format!("{name}.unilog.out")))
}

fn stdout(name: &str) -> String {
    decode_stdout(&fixture(&format!("{name}.out")))
}

/// Parse in uneven chunks to exercise the streaming split logic.
fn parse(text: &str, live: bool, roots: [&str; 2], chunk: usize) -> Vec<EngineEvent> {
    let mut p = Parser::new(&roots, live);
    let mut ev = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    for c in chars.chunks(chunk) {
        ev.extend(p.feed(&c.iter().collect::<String>()));
    }
    ev.extend(p.finish());
    ev
}

#[derive(Default, Debug)]
struct Agg {
    items: Vec<(ActionClass, String, u64)>,
    completed: Vec<(String, u64)>,
    progress: usize,
    failed: Vec<(String, u64, u32, String)>,
    retry_limits: usize,
    summary: Option<(Totals, Totals, Totals)>,
    fatal: Option<String>,
}

fn agg(ev: &[EngineEvent]) -> Agg {
    let mut a = Agg::default();
    for e in ev {
        match e {
            EngineEvent::Item { cls, path, size } => a.items.push((*cls, path.clone(), *size)),
            EngineEvent::FileCompleted { path, size } => a.completed.push((path.clone(), *size)),
            EngineEvent::FileProgress { .. } => a.progress += 1,
            EngineEvent::Failed { path, size, code, message, .. } => a.failed.push((path.clone(), *size, *code, message.clone())),
            EngineEvent::RetryLimit => a.retry_limits += 1,
            EngineEvent::Summary { dirs, files, bytes } => a.summary = Some((*dirs, *files, *bytes)),
            EngineEvent::Fatal(f) => a.fatal = Some(f.clone()),
            _ => {}
        }
    }
    a
}

fn count(a: &Agg, cls: ActionClass) -> (u64, u64) {
    a.items.iter().filter(|i| i.0 == cls).fold((0, 0), |(n, b), i| (n + 1, b + i.2))
}

fn copy_totals(a: &Agg) -> (u64, u64) {
    a.items.iter().filter(|i| i.0.is_copy()).fold((0, 0), |(n, b), i| (n + 1, b + i.2))
}

#[test]
fn preview_mirror_unilog_matches_summary_and_keeps_unicode() {
    let a = agg(&parse(&unilog("preview_mirror_unilog"), false, [SRC, DST], 777));
    let (dirs, files, bytes) = a.summary.expect("summary");
    assert_eq!(files.total, 434);
    assert_eq!(files.copied, 52);
    assert_eq!(files.extras, 7);
    assert_eq!(bytes.copied, 1_920_700_028);
    assert_eq!(dirs.extras, 3);
    // Listed actions agree with robocopy's own totals.
    assert_eq!(copy_totals(&a), (files.copied, bytes.copied));
    assert_eq!(count(&a, ActionClass::Extra).0, files.extras);
    assert_eq!(count(&a, ActionClass::ExtraDir).0, dirs.extras);
    assert_eq!(count(&a, ActionClass::NewDir).0, dirs.copied);
    for c in [ActionClass::New, ActionClass::Newer, ActionClass::Older, ActionClass::Changed] {
        assert!(count(&a, c).0 > 0, "no {c:?} items");
    }
    // Lossless names from the UTF-16 log.
    let names: Vec<&str> = a.items.iter().map(|i| i.1.as_str()).collect();
    for want in ["Příliš žluťoučký kůň.txt", "rocket 🚀 launch.txt", "テスト文書.txt", "Smith & Sons report (final) v2.txt"] {
        assert!(names.iter().any(|n| n.ends_with(want)), "missing {want}");
    }
    // Long path (>300 chars) intact; extras listed under the destination root.
    assert!(names.iter().any(|n| n.len() > 300));
    assert!(a.items.iter().filter(|i| i.0 == ActionClass::Extra).all(|i| i.1.starts_with(DST)));
    assert!(a.items.iter().filter(|i| i.0.is_copy()).all(|i| i.1.starts_with(SRC)));
    // Preview: no completion events.
    assert!(a.completed.is_empty());
    assert!(a.fatal.is_none());
    assert_eq!(exit_code("preview_mirror_unilog"), 3);
}

#[test]
fn chunking_does_not_change_results() {
    let text = unilog("live_copy_st_unilog");
    let whole = parse(&text, true, [SRC, DST], usize::MAX);
    for chunk in [1, 2, 3, 7, 64, 4093] {
        assert_eq!(parse(&text, true, [SRC, DST], chunk), whole, "chunk size {chunk}");
    }
}

#[test]
fn preview_stdout_variants_agree() {
    // Same run, three encodings: CP437 stdout, UTF-8 stdout (chcp 65001), unilog.
    let reference = agg(&parse(&unilog("preview_mirror_unilog"), false, [SRC, DST], 4096));
    for name in ["preview_mirror", "preview_mirror_utf8", "preview_mirror_nounicode"] {
        let a = agg(&parse(&stdout(name), false, [SRC, DST], 4096));
        assert_eq!(a.summary, reference.summary, "{name}");
        assert_eq!(copy_totals(&a), copy_totals(&reference), "{name}");
        assert_eq!(count(&a, ActionClass::Extra), count(&reference, ActionClass::Extra), "{name}");
    }
}

#[test]
fn preview_copy_lists_extras_without_mirror() {
    let a = agg(&parse(&stdout("preview_copy"), false, [SRC, DST], 4096));
    let (_, files, bytes) = a.summary.unwrap();
    assert_eq!(copy_totals(&a), (files.copied, bytes.copied));
    // /E still reports extras (informational).
    assert_eq!(count(&a, ActionClass::Extra).0, files.extras);
}

#[test]
fn filtered_preview_excludes_masks_and_dirs() {
    let a = agg(&parse(&stdout("preview_filtered"), false, [SRC, DST], 4096));
    let (_, files, _) = a.summary.unwrap();
    assert!(files.total < 434);
    for (_, p, _) in &a.items {
        let l = p.to_lowercase();
        assert!(!l.ends_with(".dwl2") && !l.ends_with(".dwl") && !l.ends_with(".tmp"), "{p}");
        assert!(!l.contains("\\.git\\") && !l.contains("\\~snapshot\\"), "{p}");
    }
}

#[test]
fn unc_preview_parses_with_unc_roots() {
    let src = r"\\localhost\C$\SyncTest\src";
    let a = agg(&parse(&stdout("preview_mirror_unc"), false, [src, DST], 4096));
    let (_, files, bytes) = a.summary.unwrap();
    assert_eq!(copy_totals(&a), (files.copied, bytes.copied));
    assert!(a.items.iter().filter(|i| i.0.is_copy()).all(|i| i.1.starts_with(src)));
}

#[test]
fn live_single_threaded_progress_failure_and_retry() {
    let a = agg(&parse(&unilog("live_copy_st_unilog"), true, [SRC, DST], 1000));
    let (_, files, bytes) = a.summary.expect("summary");
    assert_eq!(exit_code("live_copy_st_unilog"), 11);
    assert_eq!(files.failed, 1);
    // Completed bytes equal robocopy's copied bytes exactly.
    let done: u64 = a.completed.iter().map(|c| c.1).sum();
    assert_eq!(a.completed.len() as u64, files.copied);
    assert_eq!(done, bytes.copied);
    // Per-file % for the 1.5 GB files (decimal progress) is reported.
    assert!(a.progress > 1000, "progress events: {}", a.progress);
    // The locked file: one failure with code 32 and its message, listed once despite the retry.
    assert_eq!(a.failed.len(), 1);
    let (path, size, code, msg) = &a.failed[0];
    assert!(path.ends_with("locked_open.dwg"));
    assert_eq!((*size, *code), (5_242_880, 32));
    assert!(msg.contains("being used by another process"), "{msg}");
    assert_eq!(a.items.iter().filter(|i| i.1.ends_with("locked_open.dwg")).count(), 1);
    assert_eq!(a.retry_limits, 1);
}

#[test]
fn live_multithreaded_totals_are_exact() {
    let a = agg(&parse(&unilog("live_mirror_mt_unilog"), true, [SRC, DST], 513));
    let (_, files, bytes) = a.summary.expect("summary");
    assert_eq!(files.failed, 1);
    let done: u64 = a.completed.iter().map(|c| c.1).sum();
    assert_eq!(done, bytes.copied, "completed bytes must match summary under /MT");
    assert_eq!(a.failed.len(), 1);
    assert!(a.failed[0].0.ends_with("locked_open.dwg"));
    // Glued /MT lines are repaired: every extra path is a real destination path.
    for (c, p, _) in &a.items {
        if *c == ActionClass::Extra {
            assert!(p.starts_with(DST), "{p}");
            assert_eq!(p.matches(r"C:\SyncTest").count(), 1, "glued path not split: {p}");
        }
    }
    let unique: HashSet<&str> = a.items.iter().map(|i| i.1.as_str()).collect();
    assert_eq!(unique.len(), a.items.len(), "duplicate items");
}

#[test]
fn live_stdout_mt_and_st_also_parse() {
    for name in ["live_copy_st", "live_copy_st_utf8", "live_mirror_mt", "live_copy_nounicode_st"] {
        let a = agg(&parse(&stdout(name), true, [SRC, DST], 2048));
        let (_, files, bytes) = a.summary.unwrap_or_else(|| panic!("{name}: no summary"));
        let done: u64 = a.completed.iter().map(|c| c.1).sum();
        assert_eq!(done, bytes.copied, "{name}");
        assert_eq!(a.failed.len() as u64, files.failed, "{name}");
    }
}

#[test]
fn nonexistent_source_is_fatal() {
    let a = agg(&parse(&stdout("nonexistent_source"), false, [r"C:\SyncTest\nonexistent_src", DST], 4096));
    assert_eq!(exit_code("nonexistent_source"), 16);
    assert!(a.summary.is_none());
    let f = a.fatal.expect("fatal");
    assert!(f.contains("ERROR 2"), "{f}");
    assert!(a.items.is_empty());
}

#[test]
fn backup_mode_without_privilege_is_fatal() {
    let a = agg(&parse(&stdout("live_copy_zb"), true, [SRC, DST], 4096));
    assert_eq!(exit_code("live_copy_zb"), 16);
    let f = a.fatal.expect("fatal");
    assert!(f.contains("Backup and Restore Files user rights"), "{f}");
}

#[test]
fn same_and_tweaked_are_not_actions() {
    let a = agg(&parse(&stdout("preview_mirror_is_it"), false, [SRC, DST], 4096));
    let (_, files, bytes) = a.summary.unwrap();
    // With /IS /IT robocopy counts Same/Tweaked as copied; they are listed but not delta.
    assert!(copy_totals(&a).0 <= files.copied);
    assert!(copy_totals(&a).1 <= bytes.copied);
    assert!(copy_totals(&a).0 > 0);
}

/// Folder headers drive the live "folders / files checked" scan feedback. Summed over a
/// run their file counts must equal robocopy's own Files total (including filtered scans).
#[test]
fn folder_headers_sum_to_summary_totals() {
    let cases: Vec<(&str, String, [&str; 2])> = vec![
        ("preview_mirror_unilog", unilog("preview_mirror_unilog"), [SRC, DST]),
        ("preview_mirror", stdout("preview_mirror"), [SRC, DST]),
        ("preview_copy", stdout("preview_copy"), [SRC, DST]),
        ("preview_filtered", stdout("preview_filtered"), [SRC, DST]),
        ("live_copy_st_unilog", unilog("live_copy_st_unilog"), [SRC, DST]),
    ];
    for (name, text, roots) in cases {
        let ev = parse(&text, name.starts_with("live"), roots, 509);
        let (mut dirs, mut files) = (0u64, 0u64);
        let mut last = String::new();
        for e in &ev {
            if let EngineEvent::DirScanned { path, files: n } = e {
                dirs += 1;
                files += n;
                assert!(path.starts_with(roots[0]), "{name}: header outside source: {path}");
                last = path.clone();
            }
        }
        let (d, f, _) = agg(&ev).summary.unwrap_or_else(|| panic!("{name}: summary"));
        // Files match exactly. Folders excluded with /XD are counted in robocopy's Dirs
        // total but get no header, so the folder count can only fall short of it.
        assert_eq!(files, f.total, "{name}: folder-header file counts vs summary");
        assert!(dirs <= d.total && dirs > 0, "{name}: {dirs} folder headers vs {} total", d.total);
        if !name.contains("filtered") {
            assert_eq!(dirs, d.total, "{name}: folder headers vs summary");
        }
        assert!(!last.is_empty(), "{name}: no folder headers");
    }
}

/// With /COPY:...S or ...O robocopy lists "Modified" files: same size and timestamp,
/// different change time (seen on Server 2019, Synology source). They are copied and
/// counted as Copied, so the parser must classify them, or the delta misses most of the transfer.
#[test]
fn modified_label_from_server_2019() {
    let text = [
        "\u{feff}\r\n",
        r"	                   3	C:\SyncTest\src\", "\r\n",
        r"	    Modified  		  638059	C:\SyncTest\src\a.pdf", "\r\n",
        r"	    Modified  		 1244484	C:\SyncTest\src\b.pdf", "\r\n",
        r"	    New File  		     100	C:\SyncTest\src\c.txt", "\r\n",
        r"	  *EXTRA File 		      50	C:\SyncTest\dst\old.txt", "\r\n",
        "\r\n------------------------------------------------------------------------------\r\n\r\n",
        "                    Total         Copied      Skipped  Mismatch    FAILED      Extras\r\n",
        "    Dirs :              1              0            1         0         0           0\r\n",
        "   Files :              3              3            0         0         0           1\r\n",
        "   Bytes :        1882643        1882643            0         0         0          50\r\n",
        "   Times :        0:00:00        0:00:00                          0:00:00     0:00:00\r\n",
    ]
    .concat();
    for chunk in [1, 7, 4096] {
        let mut p = Parser::new(&[SRC, DST], false);
        let mut ev = Vec::new();
        let chars: Vec<char> = text.chars().collect();
        for c in chars.chunks(chunk) {
            ev.extend(p.feed(&c.iter().collect::<String>()));
        }
        ev.extend(p.finish());
        assert_eq!(p.unknown_labels, 0, "chunk {chunk}");
        let a = agg(&ev);
        let modified: Vec<_> = a.items.iter().filter(|i| i.0 == ActionClass::Modified).collect();
        assert_eq!(modified.len(), 2);
        assert!(ActionClass::Modified.is_copy());
        let copy_bytes: u64 = a.items.iter().filter(|i| i.0.is_copy()).map(|i| i.2).sum();
        let (_, files, bytes) = a.summary.expect("summary");
        assert_eq!(files.copied, 3);
        assert_eq!(copy_bytes, bytes.copied);
    }
}
