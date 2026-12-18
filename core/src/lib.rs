//! Shared Windows printing engine for the GPUI app and command-line client.
#[cfg(not(all(windows, target_pointer_width = "64")))]
compile_error!("This build requires 64-bit Windows.");
pub mod desk;
mod process;
mod script;
mod windows;
use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
pub use windows::{find_engine, paper, printers, timestamp};
const LIMIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Printer {
    pub name: String,
    pub port: String,
}
#[derive(Debug, Clone)]
pub struct Paper {
    pub local: String,
    pub canonical: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Auto,
    Landscape,
    Portrait,
}
impl Orientation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::Landscape => "横向",
            Self::Portrait => "纵向",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Plot,
    ActiveX,
}
impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Plot => "-PLOT",
            Self::ActiveX => "ActiveX",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Job {
    pub engine: PathBuf,
    pub printer: Printer,
    pub paper: Paper,
    pub orientation: Orientation,
    pub mono: bool,
    pub mode: Mode,
}
impl Job {
    pub fn describe(&self) -> String {
        format!(
            "{}  ·  {}  ·  {}  ·  {}  ·  {}",
            self.printer.name,
            self.paper.local,
            self.orientation.label(),
            if self.mono { "黑白" } else { "彩色" },
            self.mode.label()
        )
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Failed(String),
    Timeout,
    Cancelled,
}
impl Status {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Failed(_) => "FAIL",
            Self::Timeout => "TIMEOUT",
            Self::Cancelled => "CANCELLED",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Ok => "已提交",
            Self::Failed(_) => "失败",
            Self::Timeout => "超时",
            Self::Cancelled => "已取消",
        }
    }
    pub fn reason(&self) -> &str {
        match self {
            Self::Failed(s) => s,
            Self::Ok => "",
            Self::Timeout => "单次执行超过 60 秒",
            Self::Cancelled => "用户取消",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub status: Status,
    pub seconds: f64,
}
#[derive(Debug)]
pub enum Event {
    Message(String),
    Started(usize, String),
    Finished(usize, Row),
}
#[derive(Default, Debug)]
pub struct Summary {
    pub ok: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub timed_out: usize,
    pub csv: Option<PathBuf>,
    pub tested: Option<Mode>,
}
impl Summary {
    pub fn title(&self) -> String {
        format!(
            "已提交 {}   失败 {}   超时 {}   取消 {}",
            self.ok, self.failed, self.timed_out, self.cancelled
        )
    }
}

pub fn dwg(p: &Path) -> bool {
    p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dwg")) && p.is_file()
}
fn natural_cmp(mut a: &[u8], mut b: &[u8]) -> std::cmp::Ordering {
    // Compare significant digits directly so even very long drawing IDs work.
    fn number<'a>(s: &mut &'a [u8]) -> &'a [u8] {
        let len = s.iter().take_while(|c| c.is_ascii_digit()).count();
        let (digits, rest) = s.split_at(len);
        *s = rest;
        let zeros = digits.iter().take_while(|&&c| c == b'0').count();
        &digits[zeros..]
    }

    let original = (a, b);
    while let (Some(&x), Some(&y)) = (a.first(), b.first()) {
        let order = if x.is_ascii_digit() && y.is_ascii_digit() {
            let left = number(&mut a);
            let right = number(&mut b);
            left.len().cmp(&right.len()).then_with(|| left.cmp(right))
        } else {
            a = &a[1..];
            b = &b[1..];
            x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase())
        };
        if !order.is_eq() {
            return order;
        }
    }
    a.len()
        .cmp(&b.len())
        .then_with(|| original.0.cmp(original.1))
}

pub fn scan(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir)? {
        let p = entry?.path();
        if dwg(&p) {
            paths.push(p)
        }
    }
    sort_drawings(&mut paths);
    Ok(paths)
}
fn sort_drawings(paths: &mut [PathBuf]) {
    paths.sort_by(|a, b| {
        natural_cmp(
            a.file_name().unwrap().as_encoded_bytes(),
            b.file_name().unwrap().as_encoded_bytes(),
        )
    });
}
pub fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
pub fn is_engine(p: &Path) -> bool {
    p.is_file() && name(p).eq_ignore_ascii_case("accoreconsole.exe")
}
pub fn data_dir() -> PathBuf {
    env::var_os("APPDATA")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir)
        .join("CadBatchPrint")
}
fn create_output(dir: &Path, sub: &str, prefix: &str, ext: &str) -> io::Result<(PathBuf, File)> {
    let dir = dir.join(sub);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{prefix}_{}.{ext}", process::id()));
    let f = File::create_new(&path)?;
    Ok((path, f))
}
pub fn new_log() -> io::Result<(PathBuf, File)> {
    create_output(&data_dir(), "logs", "batch", "log")
}
pub fn log_line(file: &mut Option<File>, msg: &str) -> String {
    let time = timestamp();
    let body = format!(
        "{}:{}:{}  {}",
        &time[9..11],
        &time[11..13],
        &time[13..15],
        msg
    );
    if let Some(f) = file
        && let Err(e) = writeln!(f, "{body}")
    {
        *file = None;
        return format!("{body} （日志写入失败 {e}）");
    }
    body
}
fn field(s: &str) -> String {
    let prefix = if s.trim_start().starts_with(['=', '+', '-', '@']) {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", s.replace('"', "\"\""))
}
fn write_csv(dir: &Path, rows: &[Row]) -> io::Result<PathBuf> {
    let (path, mut f) = create_output(dir, "results", "result", "csv")?;
    write!(f, "\u{feff}文件名,状态,耗时(秒),原因\r\n")?;
    for row in rows {
        write!(
            f,
            "{},{},{:.1},{}\r\n",
            field(&row.name),
            row.status.code(),
            row.seconds,
            field(row.status.reason())
        )?;
    }
    f.flush()?;
    Ok(path)
}

pub fn run(
    job: &Job,
    files: &[PathBuf],
    test: bool,
    cancel: &AtomicBool,
    send: impl FnMut(Event),
) -> io::Result<Summary> {
    if !is_engine(&job.engine) {
        return Err(io::Error::other("请指定有效的 accoreconsole.exe"));
    }
    if job.printer.name.is_empty() || job.paper.local.is_empty() {
        return Err(io::Error::other("请先选择支持 A4 的打印机"));
    }
    if files.is_empty()
        || (test && files.len() != 1)
        || files
            .iter()
            .any(|p| !p.extension().is_some_and(|s| s.eq_ignore_ascii_case("dwg")))
    {
        return Err(io::Error::other("无效的 DWG 文件列表"));
    }
    Ok(execute(
        job,
        files,
        test,
        cancel,
        send,
        &data_dir(),
        |p, m| {
            process::one(job, p, m, cancel, LIMIT).unwrap_or_else(|e| Status::Failed(e.to_string()))
        },
    ))
}

fn execute(
    job: &Job,
    files: &[PathBuf],
    test: bool,
    cancel: &AtomicBool,
    mut send: impl FnMut(Event),
    dir: &Path,
    mut print: impl FnMut(&Path, Mode) -> Status,
) -> Summary {
    let mut rows = Vec::with_capacity(files.len());
    let mut summary = Summary::default();
    send(Event::Message(format!(
        "{} {} 张  ·  {}  ·  {}",
        if test { "测试打印" } else { "批量打印" },
        files.len(),
        job.describe(),
        job.engine.display()
    )));
    for (i, file) in files.iter().enumerate() {
        let start = Instant::now();
        let name = name(file);
        let mut mode = if test { Mode::Plot } else { job.mode };
        let status = if cancel.load(Ordering::Acquire) {
            Status::Cancelled
        } else {
            send(Event::Started(i, name.clone()));
            let first = print(file, mode);
            if test
                && matches!(first, Status::Failed(_) | Status::Timeout)
                && !cancel.load(Ordering::Acquire)
            {
                send(Event::Message(format!(
                    "-PLOT 未完成（{}），尝试 ActiveX",
                    first.reason()
                )));
                mode = Mode::ActiveX;
                print(file, mode)
            } else {
                first
            }
        };
        match status {
            Status::Ok => {
                summary.ok += 1;
                if test {
                    summary.tested = Some(mode)
                }
            }
            Status::Failed(_) => summary.failed += 1,
            Status::Timeout => summary.timed_out += 1,
            Status::Cancelled => summary.cancelled += 1,
        }
        let row = Row {
            name,
            status,
            seconds: start.elapsed().as_secs_f64(),
        };
        send(Event::Finished(i, row.clone()));
        rows.push(row);
    }
    if !test {
        match write_csv(dir, &rows) {
            Ok(p) => {
                send(Event::Message(format!("结果已保存到 {}", p.display())));
                summary.csv = Some(p)
            }
            Err(e) => send(Event::Message(format!("无法保存 CSV，详见日志。{e}"))),
        }
    }
    summary
}

pub fn selftest() -> io::Result<()> {
    let mut job = Job {
        engine: PathBuf::new(),
        printer: Printer {
            name: "Test Printer".into(),
            port: String::new(),
        },
        paper: Paper {
            local: "A4".into(),
            canonical: "ISO_A4".into(),
        },
        orientation: Orientation::Auto,
        mono: true,
        mode: Mode::Plot,
    };
    for orientation in [
        Orientation::Auto,
        Orientation::Landscape,
        Orientation::Portrait,
    ] {
        job.orientation = orientation;
        for mono in [true, false] {
            job.mono = mono;
            for mode in [Mode::Plot, Mode::ActiveX] {
                let s = script::render(&job, mode, Path::new("C:/Temp/plot.ok"))?;
                let required = match mode {
                    Mode::Plot => ["._-plot", "_Fit", "_Center", "_Extents", "_Millimeters"],
                    Mode::ActiveX => [
                        "vla-PlotToDevice",
                        "vla-put-CanonicalMediaName",
                        "ISO_A4",
                        "vla-put-StandardScale",
                        "vla-put-PlotRotation",
                    ],
                };
                if !required.iter().all(|k| s.contains(k))
                    || !s.contains(r#"(command "._quit" "_y")"#)
                    || s.contains("monochrome.ctb") != mono
                    || s.contains("(if (> _dx _dy)") != (orientation == Orientation::Auto)
                {
                    return Err(io::Error::other("出图脚本自检失败"));
                }
                windows::ansi(&s)?;
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests;
