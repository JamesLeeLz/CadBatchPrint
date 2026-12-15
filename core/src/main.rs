use cad_core::*;
use std::{
    env,
    io::{self, Write},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
static STOP: AtomicBool = AtomicBool::new(false);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetConsoleCtrlHandler(callback: extern "system" fn(u32) -> i32, add: i32) -> i32;
}
extern "system" fn interrupt(code: u32) -> i32 {
    if code <= 1 {
        STOP.store(true, Ordering::Release);
        1
    } else {
        0
    }
}
fn ask(label: &str) -> io::Result<String> {
    print!("{label}  ");
    io::stdout().flush()?;
    let mut line = String::new();
    if io::stdin().read_line(&mut line)? == 0 {
        return Err(io::Error::other("输入已结束"));
    }
    Ok(line.trim().trim_matches('"').to_owned())
}
fn interactive() -> io::Result<()> {
    let arg = env::args_os().nth(1);
    let version = concat!(
        env!("CARGO_PKG_VERSION_MAJOR"),
        ".",
        env!("CARGO_PKG_VERSION_MINOR")
    );
    if arg.as_ref().is_some_and(|s| s == "--version" || s == "-V") {
        println!("CadBatchPrint {version}");
        return Ok(());
    }
    println!("CadBatchPrint {version}   /   A4 · 范围 · 布满图纸 · 居中");
    if arg
        .as_ref()
        .is_some_and(|s| s == "--selftest" || s == "-t" || s == "selftest")
    {
        selftest()?;
        println!("脚本自检通过（12 组组合，未启动 AutoCAD）");
        println!("自动识别引擎 {:?}", find_engine());
        return Ok(());
    }
    let list = printers()?;
    for (i, p) in list.iter().enumerate() {
        println!("  [{}]  {}  ({})", i + 1, p.name, p.port)
    }
    if arg.as_ref().is_some_and(|s| s == "--list") {
        println!("检测到 {} 台打印机", list.len());
        for p in list {
            println!("{}  {:?}", p.name, paper(&p))
        }
        return Ok(());
    }
    if list.is_empty() {
        return Err(io::Error::other("未找到打印机"));
    }
    let n = ask("选择打印机编号")?.parse::<usize>().unwrap_or(0);
    let printer = list
        .get(n.wrapping_sub(1))
        .ok_or_else(|| io::Error::other("编号无效"))?
        .clone();
    let paper = paper(&printer)?;
    let engine = match find_engine() {
        Some(p) => p,
        None => PathBuf::from(ask("拖入 accoreconsole.exe 并回车")?),
    };
    if !is_engine(&engine) {
        return Err(io::Error::other("找不到 accoreconsole.exe"));
    }
    let source = match arg {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from(ask("拖入文件夹或单张 DWG 并回车")?),
    };
    let files = if dwg(&source) {
        vec![source]
    } else {
        scan(&source)?
    };
    if files.is_empty() {
        return Err(io::Error::other("没有找到图纸"));
    }
    let orientation = match ask("方向   回车 自动 / 1 横向 / 2 纵向")?.as_str() {
        "1" => Orientation::Landscape,
        "2" => Orientation::Portrait,
        "" => Orientation::Auto,
        _ => return Err(io::Error::other("方向无效")),
    };
    let mono = ask("颜色   回车 黑白 / 1 彩色")? != "1";
    let mut job = Job {
        engine,
        printer,
        paper,
        mono,
        orientation,
        mode: Mode::Plot,
    };
    println!(
        "{} 张图纸   {}   {}",
        files.len(),
        job.describe(),
        job.engine.display()
    );
    let (path, file) = new_log()?;
    let mut log = Some(file);
    println!("日志 {}   运行中按 Ctrl+C 取消", path.display());
    let mut notify = |event| {
        let msg = match event {
            Event::Message(s) => s,
            Event::Started(i, n) => format!("[{}] {n}", i + 1),
            Event::Finished(_, r) => format!(
                "{} {} {:.1}s {}",
                r.name,
                r.status.label(),
                r.seconds,
                r.status.reason()
            ),
        };
        println!("{}", log_line(&mut log, &msg));
    };
    if unsafe { SetConsoleCtrlHandler(interrupt, 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if ask(&format!(
        "测试打印 {}？失败会用 ActiveX 重试一次。输入 Y 试打，回车跳过",
        name(&files[0])
    ))?
    .eq_ignore_ascii_case("y")
    {
        let report = run(&job, &files[..1], true, &STOP, &mut notify)?;
        match report.tested {
            Some(m) => job.mode = m,
            None => return Err(io::Error::other("试打未完成")),
        }
    }
    if !STOP.load(Ordering::Acquire)
        && ask(&format!(
            "打印全部 {} 张（含试打图纸）？输入 PRINT 确认，回车退出",
            files.len()
        ))? == "PRINT"
    {
        let report = run(&job, &files, false, &STOP, &mut notify)?;
        notify(Event::Message(report.title()));
        if report.ok != files.len() || report.csv.is_none() {
            return Err(io::Error::other("部分任务未完成，请检查日志"));
        }
    }
    Ok(())
}
fn main() {
    let result = interactive();
    if let Err(ref e) = result {
        eprintln!("错误  {e}")
    }
    if env::args_os().len() == 1 {
        let _ = ask("按回车退出");
    }
    if result.is_err() {
        std::process::exit(1)
    }
}
