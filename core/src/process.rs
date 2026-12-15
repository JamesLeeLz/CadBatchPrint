use crate::{Job, Mode, Status, script, windows};
use std::{
    env, fs, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

const HIDDEN: u32 = 0x08000000;
static SERIAL: AtomicU64 = AtomicU64::new(0);
pub(crate) fn id() -> String {
    format!(
        "{}_{}_{}",
        windows::timestamp(),
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    )
}

pub(crate) struct Scratch(pub PathBuf);
impl Scratch {
    pub fn create() -> io::Result<Self> {
        let root = windows::short(&env::temp_dir());
        let dir = root.join(format!("cbp_{}", id()));
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        for file in ["plot.scr", "plot.ok"] {
            let _ = fs::remove_file(self.0.join(file));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

fn stop(child: &mut Child) {
    if let Some(root) = env::var_os("SystemRoot") {
        let _ = Command::new(PathBuf::from(root).join("System32/taskkill.exe"))
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .creation_flags(HIDDEN)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn one(
    job: &Job,
    dwg: &Path,
    mode: Mode,
    cancel: &AtomicBool,
    limit: Duration,
) -> io::Result<Status> {
    if !dwg.is_file() {
        return Err(io::Error::other("图纸不存在或无法读取"));
    }
    let scratch = Scratch::create()?;
    let scr = scratch.0.join("plot.scr");
    let marker = scratch.0.join("plot.ok");
    let data = script::render(job, mode, &marker)?;
    fs::write(&scr, windows::ansi(&data)?)?;
    if cancel.load(Ordering::Acquire) {
        return Ok(Status::Cancelled);
    }
    // Never shorten the script filename. AutoCAD may append ".scr" twice.
    let mut child = Command::new(&job.engine)
        .arg("/i")
        .arg(windows::short(dwg))
        .arg("/s")
        .arg(&scr)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(HIDDEN)
        .spawn()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(exit)) => {
                if !exit.success() {
                    return Ok(Status::Failed(format!("accoreconsole 异常退出 ({exit})")));
                }
                return Ok(
                    match fs::read_to_string(&marker).unwrap_or_default().trim() {
                        "OK" => Status::Ok,
                        "FAIL" => Status::Failed(format!("{} 返回失败", mode.label())),
                        _ => Status::Failed(
                            "未收到完成标记，请核对打印机、纸张及 AutoCAD 提示序列".into(),
                        ),
                    },
                );
            }
            Err(e) => {
                stop(&mut child);
                return Err(e);
            }
            Ok(None) => {}
        }
        let cancelled = cancel.load(Ordering::Acquire);
        if cancelled || start.elapsed() >= limit {
            stop(&mut child);
            return Ok(if cancelled {
                Status::Cancelled
            } else {
                Status::Timeout
            });
        }
        thread::sleep(Duration::from_millis(100));
    }
}
