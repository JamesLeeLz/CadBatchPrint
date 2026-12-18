//! Desktop state lives outside the renderer. Background threads only send events.
use crate::*;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Page {
    Queue,
    Log,
    Devices,
    Confirm,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Engine,
    Folder,
    Files,
    Single,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    Idle,
    Picking,
    Scanning,
    Devices,
    Paper,
    Printing,
}
enum Update {
    Devices(io::Result<Vec<Printer>>),
    Media(io::Result<Paper>),
    Scan(PathBuf, io::Result<Vec<PathBuf>>, bool),
    Print(Event),
    Done(io::Result<Summary>),
}

pub struct Desk {
    pub page: Page,
    pub busy: Busy,
    pub engine: Option<PathBuf>,
    pub folder: Option<PathBuf>,
    pub files: Vec<PathBuf>,
    pub rows: Vec<Option<Row>>,
    pub current: Option<usize>,
    pub devices: Vec<Printer>,
    pub selected: Option<usize>,
    pub media: Option<Paper>,
    pub orientation: Orientation,
    pub mono: bool,
    pub mode: Mode,
    pub notes: VecDeque<String>,
    pub status: String,
    pub log_path: Option<PathBuf>,
    pub csv: Option<PathBuf>,
    pub done: usize,
    pub total: usize,
    pub sample: bool,
    pub last_ok: Option<bool>,
    log: Option<File>,
    cancel: Arc<AtomicBool>,
    rx: Option<Receiver<Update>>,
}
impl Desk {
    pub(crate) fn blank() -> Self {
        Self {
            page: Page::Queue,
            busy: Busy::Idle,
            engine: None,
            folder: None,
            files: vec![],
            rows: vec![],
            current: None,
            devices: vec![],
            selected: None,
            media: None,
            orientation: Orientation::Auto,
            mono: true,
            mode: Mode::Plot,
            notes: VecDeque::new(),
            status: "就绪".into(),
            log_path: None,
            csv: None,
            log: None,
            done: 0,
            total: 0,
            sample: false,
            last_ok: None,
            cancel: Arc::new(AtomicBool::new(false)),
            rx: None,
        }
    }
}
impl Default for Desk {
    fn default() -> Self {
        let mut desk = Self::blank();
        desk.engine = find_engine();
        match new_log() {
            Ok((path, f)) => {
                desk.log = Some(f);
                desk.log_path = Some(path)
            }
            Err(e) => desk.note(format!("无法创建日志文件  {e}")),
        }
        if let Some(exe) = &desk.engine {
            desk.note(format!("已识别 {}", exe.display()))
        } else {
            desk.note("未找到 accoreconsole.exe，请浏览选择")
        }
        desk
    }
}
impl Desk {
    pub fn note(&mut self, s: impl Into<String>) {
        let s = s.into();
        if self.notes.len() >= 500 {
            self.notes.pop_back();
        }
        self.notes.push_front(log_line(&mut self.log, &s));
        self.status = s;
    }
    pub fn editable(&self) -> bool {
        self.busy == Busy::Idle && self.page != Page::Confirm
    }
    pub fn stopping(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
    pub fn stop(&mut self) {
        if self.busy == Busy::Printing {
            self.cancel.store(true, Ordering::Release);
            self.note("正在取消，已提交到打印机的任务无法撤回")
        }
    }
    fn worker(&mut self, busy: Busy, work: impl FnOnce(Sender<Update>) + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.busy = busy;
        self.rx = Some(rx);
        thread::spawn(move || work(tx));
    }
    pub fn refresh(&mut self) {
        if !self.editable() {
            return;
        }
        self.media = None;
        self.note("正在查找本地和网络打印机…");
        self.worker(Busy::Devices, |tx| {
            let _ = tx.send(Update::Devices(printers()));
        })
    }
    pub fn select(&mut self, index: usize) {
        if !self.editable() {
            return;
        }
        let Some(printer) = self.devices.get(index).cloned() else {
            return;
        };
        if self.selected != Some(index) {
            self.mode = Mode::Plot
        }
        self.selected = Some(index);
        self.media = None;
        self.page = Page::Queue;
        self.note(format!("正在检测 {} 的 A4 纸张…", printer.name));
        self.worker(Busy::Paper, move |tx| {
            let _ = tx.send(Update::Media(paper(&printer)));
        })
    }
    pub fn picked(&mut self, kind: Pick, paths: Vec<PathBuf>) {
        if !self.editable() || paths.is_empty() {
            return;
        }
        let path = &paths[0];
        match kind {
            Pick::Engine => {
                if is_engine(path) {
                    self.note(format!("已选择 {}", path.display()));
                    self.engine = Some(path.clone());
                    self.mode = Mode::Plot;
                } else {
                    self.note("请选择 AutoCAD 安装目录中的 accoreconsole.exe")
                }
            }
            Pick::Single => {
                if !dwg(path) {
                    self.note("请选择一张 DWG 图纸");
                    return;
                }
                self.folder = None;
                self.set_files(vec![path.clone()]);
                self.confirm(true);
            }
            Pick::Folder => self.scan_folder(path.clone(), false),
            Pick::Files => {
                if !paths.iter().all(|p| dwg(p)) {
                    self.note("请仅选择 DWG 文件，或单独拖入一个文件夹。原队列未更改");
                    return;
                }
                let mut seen = std::collections::HashSet::new();
                let mut files: Vec<_> = paths
                    .into_iter()
                    .filter(|p| seen.insert(p.clone()))
                    .collect();
                sort_drawings(&mut files);
                self.folder = None;
                self.set_files(files);
                self.page = Page::Queue;
                self.note(format!("仅加入已选的 {} 张图纸", self.files.len()));
            }
        }
    }
    pub fn dropped(&mut self, paths: &[PathBuf]) {
        if !self.editable() {
            return;
        }
        if let [folder] = paths && folder.is_dir() {
            self.scan_folder(folder.clone(), false);
        } else {
            self.picked(Pick::Files, paths.to_vec());
        }
    }
    pub fn review_batch(&mut self) {
        if let Some(folder) = self.folder.clone() {
            self.scan_folder(folder, true);
        } else {
            self.confirm(false);
        }
    }
    pub fn scan_folder(&mut self, folder: PathBuf, review: bool) {
        if !self.editable() {
            return;
        }
        self.note("正在读取图纸…");
        self.page = Page::Queue;
        self.worker(Busy::Scanning, move |tx| {
            let result = scan(&folder);
            let _ = tx.send(Update::Scan(folder, result, review));
        })
    }
    fn set_files(&mut self, files: Vec<PathBuf>) {
        self.files = files;
        self.rows = vec![None; self.files.len()];
        self.done = 0;
        self.total = 0;
        self.current = None;
        self.last_ok = None;
    }
    pub fn device(&self) -> Option<&Printer> {
        self.selected.and_then(|i| self.devices.get(i))
    }
    pub fn job(&self) -> Result<Job, &'static str> {
        let engine = self.engine.clone().ok_or("请浏览选择 accoreconsole.exe")?;
        let printer = self.device().cloned().ok_or("请先选择打印机")?;
        let paper = self
            .media
            .clone()
            .ok_or("所选打印机未匹配到 A4，请更换打印机")?;
        Ok(Job {
            engine,
            printer,
            paper,
            orientation: self.orientation,
            mono: self.mono,
            mode: self.mode,
        })
    }
    pub fn confirm(&mut self, sample: bool) {
        if !self.editable() {
            return;
        }
        if let Err(e) = self.job() {
            self.note(e);
            return;
        }
        if self.files.is_empty() {
            self.note("队列为空，请选择 DWG 文件或图纸文件夹");
            return;
        }
        self.page = Page::Confirm;
        self.sample = sample;
        self.status = "请核对打印设置".into();
    }
    pub fn start(&mut self) {
        if self.page != Page::Confirm || self.busy != Busy::Idle {
            return;
        }
        self.page = Page::Queue;
        let mut job = match self.job() {
            Ok(j) => j,
            Err(e) => {
                self.note(e);
                return;
            }
        };
        let test = self.sample;
        if test {
            job.mode = Mode::Plot
        } else {
            self.csv = None
        }
        let files = if test {
            self.files[..1].to_vec()
        } else {
            self.files.clone()
        };
        self.rows.fill(None);
        self.total = files.len();
        self.done = 0;
        self.last_ok = None;
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        self.worker(Busy::Printing, move |tx| {
            let res = run(&job, &files, test, &cancel, |event| {
                let _ = tx.send(Update::Print(event));
            });
            let _ = tx.send(Update::Done(res));
        });
    }
    pub fn polling(&self) -> bool {
        self.rx.is_some()
    }
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        for _ in 0..128 {
            let Some(rx) = &self.rx else { break };
            let msg = match rx.try_recv() {
                Ok(msg) => msg,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) => {
                    self.rx = None;
                    self.current = None;
                    self.busy = Busy::Idle;
                    self.note("后台任务意外中止，请检查日志");
                    return true;
                }
            };
            changed = true;
            if !matches!(msg, Update::Print(_)) {
                self.busy = Busy::Idle;
                self.rx = None;
            }
            match msg {
                Update::Devices(result) => {
                    let previous = self.device().cloned();
                    self.selected = None;
                    self.devices.clear();
                    match result {
                        Ok(devices) if !devices.is_empty() => {
                            self.devices = devices;
                            let index = self
                                .devices
                                .iter()
                                .position(|p| Some(p) == previous.as_ref());
                            if index.is_some() {
                                self.selected = index
                            } else {
                                self.mode = Mode::Plot
                            }
                            self.select(index.unwrap_or(0));
                        }
                        Ok(_) => self.note("未发现打印机，请连接设备后刷新"),
                        Err(e) => self.note(format!("无法读取打印机  {e}")),
                    }
                }
                Update::Media(res) => match res {
                    Ok(media) => {
                        self.note(format!(
                            "纸张已就绪  {}  /  {}",
                            media.local, media.canonical
                        ));
                        self.media = Some(media)
                    }
                    Err(e) => self.note(e.to_string()),
                },
                Update::Scan(folder, res, review) => match res {
                    Ok(files) => {
                        self.note(format!(
                            "共 {} 张图纸  ·  {}",
                            files.len(),
                            folder.display()
                        ));
                        self.folder = Some(folder);
                        self.set_files(files);
                        if review {
                            self.confirm(false)
                        }
                    }
                    Err(e) => {
                        self.folder = None;
                        self.set_files(vec![]);
                        self.note(format!("读取图纸失败  {e}"))
                    }
                },
                Update::Print(ev) => match ev {
                    Event::Message(msg) => self.note(msg),
                    Event::Started(i, n) => {
                        self.current = Some(i);
                        self.note(format!("正在打印  {n}"))
                    }
                    Event::Finished(i, row) => {
                        self.current = None;
                        self.done += 1;
                        self.note(format!(
                            "[{}/{}] {}  {}  {:.1}s  {}",
                            i + 1,
                            self.total,
                            row.name,
                            row.status.label(),
                            row.seconds,
                            row.status.reason()
                        ));
                        self.rows[i] = Some(row)
                    }
                },
                Update::Done(res) => {
                    self.current = None;
                    match res {
                        Ok(report) => {
                            self.last_ok = Some(report.ok == self.total);
                            if self.sample {
                                if let Some(mode) = report.tested {
                                    self.mode = mode;
                                    self.note(format!(
                                        "测试已提交，批量将使用 {}。请检查实际出纸",
                                        mode.label()
                                    ))
                                } else if report.cancelled > 0 {
                                    self.note("已取消测试打印")
                                } else {
                                    self.note("测试打印失败，请在运行日志中查看原因");
                                    self.page = Page::Log
                                }
                            } else {
                                let title = report.title();
                                self.csv = report.csv;
                                self.note(if self.csv.is_none() {
                                    format!("{title}  ·  CSV 保存失败")
                                } else {
                                    title
                                });
                            }
                        }
                        Err(e) => {
                            self.last_ok = Some(false);
                            self.note(e.to_string())
                        }
                    }
                }
            }
        }
        changed
    }
}
impl Drop for Desk {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
