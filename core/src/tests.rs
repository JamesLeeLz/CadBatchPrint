use super::*;
use std::process::Command;

fn job() -> Job {
    Job {
        engine: PathBuf::new(),
        printer: Printer {
            name: "Test".into(),
            port: String::new(),
        },
        paper: Paper {
            local: "A4".into(),
            canonical: "A4".into(),
        },
        orientation: Orientation::Auto,
        mono: true,
        mode: Mode::Plot,
    }
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = env::temp_dir().join(format!("cad-test-{}-{id}", process::id()));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn scripts() {
    selftest().unwrap()
}
#[test]
fn sorted_flat_scan() {
    let t = Temp::new();
    for file in [
        "b.DWG",
        "a.dwg",
        "c.dxf",
        "中文.dwG",
        "1.dwg.bak",
        "100.dwg",
        "20.dwg",
        "2.dwg",
        "图10-1.dwg",
        "图2-10.dwg",
        "图2-3.dwg",
    ] {
        fs::write(t.0.join(file), "").unwrap()
    }
    fs::create_dir(t.0.join("folder.dwg")).unwrap();
    fs::write(t.0.join("folder.dwg/nested.dwg"), "").unwrap();
    assert_eq!(
        scan(&t.0)
            .unwrap()
            .iter()
            .map(|p| name(p))
            .collect::<Vec<_>>(),
        [
            "2.dwg",
            "20.dwg",
            "100.dwg",
            "a.dwg",
            "b.DWG",
            "中文.dwG",
            "图2-3.dwg",
            "图2-10.dwg",
            "图10-1.dwg"
        ]
    );
}
#[test]
fn retry_only_during_test() {
    let t = Temp::new();
    let mut modes = vec![];
    let report = execute(
        &job(),
        &["a.dwg".into()],
        true,
        &AtomicBool::new(false),
        |_| {},
        &t.0,
        |_, mode| {
            modes.push(mode);
            if mode == Mode::Plot {
                Status::Failed("bad".into())
            } else {
                Status::Ok
            }
        },
    );
    assert_eq!(modes, [Mode::Plot, Mode::ActiveX]);
    assert_eq!(report.tested, Some(Mode::ActiveX));
    assert!(report.csv.is_none());
}
#[test]
fn results_and_cancel() {
    let t = Temp::new();
    let stop = AtomicBool::new(false);
    let mut calls = 0;
    let mut j = job();
    j.mode = Mode::ActiveX;
    let report = execute(
        &j,
        &[
            "图,纸.dwg".into(),
            "b.dwg".into(),
            "c.dwg".into(),
            "=1.dwg".into(),
        ],
        false,
        &stop,
        |_| {},
        &t.0,
        |_, mode| {
            assert_eq!(mode, Mode::ActiveX);
            calls += 1;
            match calls {
                1 => Status::Failed("x\"y".into()),
                2 => Status::Timeout,
                _ => {
                    stop.store(true, Ordering::Release);
                    Status::Ok
                }
            }
        },
    );
    assert_eq!(calls, 3);
    assert_eq!(
        (report.ok, report.failed, report.timed_out, report.cancelled),
        (1, 1, 1, 1)
    );
    let data = fs::read_to_string(report.csv.unwrap()).unwrap();
    assert!(data.starts_with("\u{feff}文件名,状态,耗时(秒),原因\r\n"));
    assert!(
        data.contains("\"图,纸.dwg\",FAIL,")
            && data.contains("\"x\"\"y\"")
            && data.contains("\"'=1.dwg\",CANCELLED,")
    );
    assert_eq!(data.lines().count(), 5);
}
#[test]
fn cancel_does_not_retry() {
    let t = Temp::new();
    let stop = AtomicBool::new(false);
    let mut calls = 0;
    let report = execute(
        &job(),
        &["a.dwg".into()],
        true,
        &stop,
        |_| {},
        &t.0,
        |_, _| {
            calls += 1;
            stop.store(true, Ordering::Release);
            Status::Cancelled
        },
    );
    assert_eq!(calls, 1);
    assert_eq!(report.cancelled, 1);
}
fn fake(dir: &Path) -> PathBuf {
    let exe = dir.join("accoreconsole.exe");
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    assert!(
        Command::new(rustc)
            .arg("--edition=2024")
            .arg("fixtures/fake.rs")
            .arg("-o")
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    exe
}
#[test]
fn child_process_and_marker() {
    let t = Temp::new();
    let mut j = job();
    j.engine = fake(&t.0);
    let path = t.0.join("含 空格.dwg");
    for (case, code) in [
        ("ok", "OK"),
        ("missing", "FAIL"),
        ("fail", "FAIL"),
        ("exit", "FAIL"),
        ("hang", "TIMEOUT"),
        ("cancel", "CANCELLED"),
    ] {
        fs::write(&path, case).unwrap();
        let stop = AtomicBool::new(false);
        let limit = if case == "hang" {
            Duration::from_millis(350)
        } else {
            Duration::from_secs(5)
        };
        let result = std::thread::scope(|scope| {
            if case == "cancel" {
                scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(250));
                    stop.store(true, Ordering::Release)
                });
            }
            process::one(&j, &path, Mode::Plot, &stop, limit).unwrap()
        });
        assert_eq!(result.code(), code, "{case} {result:?}");
    }
}

fn settle(d: &mut desk::Desk) {
    let start = Instant::now();
    while d.polling() {
        assert!(start.elapsed() < Duration::from_secs(10));
        d.poll();
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn desktop_workflow() {
    use desk::{Busy, Desk, Page, Pick};
    let t = Temp::new();
    let mut d = Desk::blank();
    d.devices.push(job().printer);
    d.selected = Some(0);
    d.media = Some(job().paper);
    d.picked(Pick::Engine, vec![fake(&t.0)]);
    let first = t.0.join("a.dwg");
    let last = t.0.join("b.DWG");
    fs::write(&first, "ok").unwrap();
    fs::write(&last, "fail").unwrap();
    d.picked(Pick::Folder, vec![t.0.clone()]);
    settle(&mut d);
    assert_eq!(d.files.len(), 2);
    assert_eq!(d.files[0], first);
    d.confirm(true);
    assert_eq!(d.page, Page::Confirm);
    assert!(!d.editable());
    d.start();
    assert!(d.busy == Busy::Printing);
    settle(&mut d);
    assert_eq!(d.last_ok, Some(true));
    assert_eq!(d.done, 1);
    assert!(d.rows[1].is_none());
    fs::write(&first, "hang").unwrap();
    d.confirm(true);
    d.start();
    d.stop();
    settle(&mut d);
    assert_eq!(d.rows[0].as_ref().unwrap().status, Status::Cancelled);
    fs::write(t.0.join("c.dwg"), "ok").unwrap();
    d.review_batch();
    settle(&mut d);
    assert_eq!(d.page, Page::Confirm);
    assert!(!d.sample);
    assert_eq!(d.files.len(), 3);
}
#[test]
fn selected_drawings_stay_explicit_through_review() {
    use desk::{Desk, Page, Pick};
    let t = Temp::new();
    let a = t.0.join("2.dwg");
    let b = t.0.join("10.DWG");
    fs::write(&a, "").unwrap();
    fs::write(&b, "").unwrap();
    let mut d = Desk::blank();
    d.devices.push(job().printer);
    d.selected = Some(0);
    d.media = Some(job().paper);
    d.engine = Some(job().engine);

    d.dropped(std::slice::from_ref(&t.0));
    settle(&mut d);
    assert_eq!(d.files.len(), 2);
    d.picked(Pick::Files, vec![b.clone()]);
    assert!(d.folder.is_none());
    assert_eq!(d.files, [b.clone()]);
    assert_eq!(d.rows.len(), 1);
    fs::write(t.0.join("extra.dwg"), "").unwrap();
    d.review_batch();
    assert_eq!(d.page, Page::Confirm);
    assert!(!d.sample);
    assert_eq!(d.files, [b.clone()]);

    d.page = Page::Queue;
    d.dropped(std::slice::from_ref(&a));
    assert_eq!(d.files, [a.clone()]);
    d.picked(Pick::Files, vec![b.clone(), a.clone(), b.clone()]);
    assert_eq!(d.files, [a.clone(), b.clone()]);
    d.dropped(&[b.clone(), t.0.clone()]);
    d.picked(Pick::Files, vec![]);
    assert_eq!(d.files, [a.clone(), b.clone()]);
    d.dropped(&[b.clone(), a.clone()]);
    d.review_batch();
    assert_eq!(d.page, Page::Confirm);
    assert_eq!(d.files, [a, b]);
}

#[test]
fn rejects_invalid_setup() {
    let mut d = desk::Desk::blank();
    d.confirm(true);
    assert_eq!(d.page, desk::Page::Queue);
    assert!(d.job().is_err());
    d.start();
    assert!(!d.polling());
}
