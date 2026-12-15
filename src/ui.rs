use cad_core::{
    Orientation, Status,
    desk::{Busy, Desk, Page, Pick},
    name,
};
use gpui::{
    App, Application, Bounds, Context, Div, ExternalPaths, FontWeight, PathPromptOptions,
    ScrollStrategy, Timer, UniformListScrollHandle, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, relative, rgb, size, uniform_list,
};
use std::{ops::Range, path::PathBuf, time::Duration};

const INK: u32 = 0x182944;
const SOFT: u32 = 0x60708a;
const LINE: u32 = 0xdce3ed;
const CLOUD: u32 = 0xf3f6fa;
const WHITE: u32 = 0xffffff;
const BLUE: u32 = 0x205cde;
const LIGHT: u32 = 0xeaf1ff;
const GREEN: u32 = 0x087b61;
const RED: u32 = 0xb43232;
const PRODUCT: &str = concat!(
    "CadBatchPrint ",
    env!("CARGO_PKG_VERSION_MAJOR"),
    ".",
    env!("CARGO_PKG_VERSION_MINOR")
);

pub fn run() {
    Application::new().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1020.), px(720.)), cx);
        cx.on_window_closed(|cx| cx.quit()).detach();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(830.), px(570.))),
                ..Default::default()
            },
            |window, cx| {
                window.set_window_title(&format!("{PRODUCT}  ·  AutoCAD 图纸批量打印"));
                let view = cx.new(|_| {
                    let mut state = Desk::default();
                    state.refresh();
                    View {
                        state,
                        watching: false,
                        scroll: UniformListScrollHandle::new(),
                    }
                });
                let handle = view.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    handle
                        .update(cx, |v, cx| {
                            if v.state.busy == Busy::Printing {
                                v.state.stop();
                                v.state.status = "正在取消并保存结果，请稍后再次关闭窗口".into();
                                cx.notify();
                                false
                            } else {
                                true
                            }
                        })
                        .unwrap_or(true)
                });
                view
            },
        )
        .expect("无法创建 GPUI 窗口");
        cx.activate(true);
    })
}

struct View {
    state: Desk,
    watching: bool,
    scroll: UniformListScrollHandle,
}
#[derive(Clone, Copy)]
enum Action {
    Pick(Pick),
    Refresh,
    Page(Page),
    Device(usize),
    Direction(Orientation),
    Mono(bool),
    Test,
    Batch,
    Start,
    Stop,
    Log,
    Csv,
    Back,
}
#[derive(Clone, Copy)]
enum Look {
    Primary,
    Plain,
    Chosen,
    Quiet,
    Danger,
}
fn row() -> Div {
    div().flex().flex_row().items_center().gap(px(8.))
}
fn col() -> Div {
    div().flex().flex_col().min_w(px(0.))
}
fn line(text: impl Into<String>, color: u32) -> Div {
    // A flex column can measure a child at zero width before stretching it.
    // GPUI 0.2.2 caches that first no-wrap measurement, including any ellipsis.
    // Only opt in to truncation for variable-length values in horizontal rows.
    div()
        .min_w(px(0.))
        .whitespace_nowrap()
        .overflow_hidden()
        .text_color(rgb(color))
        .child(text.into())
}
fn label(s: &'static str) -> Div {
    line(s, SOFT)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
}
fn heading(s: impl Into<String>) -> Div {
    line(s, INK)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(16.))
}
fn tag(s: impl Into<String>, fg: u32, bg: u32) -> Div {
    line(s, fg)
        .bg(rgb(bg))
        .rounded(px(5.))
        .px(px(9.))
        .py(px(4.))
        .text_size(px(12.))
        .flex_shrink_0()
}
fn dot(color: u32) -> Div {
    div()
        .size(px(8.))
        .rounded_full()
        .bg(rgb(color))
        .flex_shrink_0()
}
fn rule() -> Div {
    div().w_full().h(px(1.)).bg(rgb(LINE)).flex_shrink_0()
}
fn cell(text: impl Into<String>, width: f32, color: u32) -> Div {
    line(text, color).w(px(width)).flex_shrink_0()
}
fn path_label(path: &Option<PathBuf>, fallback: &str) -> String {
    match path {
        None => fallback.into(),
        Some(p) => {
            let s = p.to_string_lossy();
            let n = s.chars().count();
            if n > 31 {
                format!("…{}", s.chars().skip(n - 30).collect::<String>())
            } else {
                s.into_owned()
            }
        }
    }
}

impl View {
    fn watch(&mut self, cx: &mut Context<Self>) {
        if self.watching || !self.state.polling() {
            return;
        }
        self.watching = true;
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(75)).await;
                let keep = this.update(cx, |v, cx| {
                    let prev = v.state.current;
                    if v.state.poll() {
                        if prev != v.state.current
                            && let Some(i) = v.state.current
                        {
                            v.scroll.scroll_to_item(i, ScrollStrategy::Center);
                        }
                        cx.notify();
                    }
                    v.watching = v.state.polling();
                    v.watching
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
    fn pick(&mut self, kind: Pick, cx: &mut Context<Self>) {
        if !self.state.editable() {
            return;
        }
        let prompt = match kind {
            Pick::Folder => "选择图纸文件夹",
            Pick::Single => "选择测试 DWG",
            Pick::Engine => "选择 accoreconsole.exe",
        };
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: kind != Pick::Folder,
            directories: kind == Pick::Folder,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        self.state.busy = Busy::Picking;
        cx.spawn(async move |this, cx| {
            let selection = result.await;
            let _ = this.update(cx, |v, cx| {
                v.state.busy = Busy::Idle;
                match selection {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            v.state.picked(kind, path)
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(e)) => v.state.note(format!("选择路径失败  {e}")),
                    Err(_) => v.state.note("文件选择窗口已关闭"),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn act(&mut self, a: Action, cx: &mut Context<Self>) {
        let d = &mut self.state;
        match a {
            Action::Page(p) if d.page != Page::Confirm => d.page = p,
            Action::Back => {
                d.page = Page::Queue;
                d.status = "已返回打印队列".into()
            }
            Action::Refresh => d.refresh(),
            Action::Device(i) => d.select(i),
            Action::Direction(o) if d.editable() => d.orientation = o,
            Action::Mono(m) if d.editable() => d.mono = m,
            Action::Log => {
                if let Some(p) = &d.log_path {
                    cx.open_with_system(p)
                }
            }
            Action::Csv => {
                if let Some(p) = &d.csv {
                    cx.open_with_system(p)
                }
            }
            Action::Start => d.start(),
            Action::Stop => d.stop(),
            Action::Batch if d.editable() => {
                if let Some(folder) = d.folder.clone() {
                    d.scan_folder(folder, true)
                } else {
                    d.note("请先选择图纸文件夹")
                }
            }
            Action::Test if d.editable() => {
                if let Err(e) = d.job() {
                    d.note(e)
                } else if d.files.is_empty() {
                    self.pick(Pick::Single, cx)
                } else {
                    d.confirm(true)
                }
            }
            Action::Pick(k) => self.pick(k, cx),
            _ => {}
        }
        cx.notify();
    }
    fn button(
        cx: &Context<Self>,
        id: &'static str,
        title: impl Into<String>,
        look: Look,
        enabled: bool,
        a: Action,
    ) -> gpui::Stateful<Div> {
        let (bg, fg, border, hover) = match look {
            Look::Primary => (BLUE, WHITE, BLUE, 0x164bbf),
            Look::Plain => (WHITE, INK, LINE, CLOUD),
            Look::Chosen => (LIGHT, BLUE, 0xb6cdfa, 0xdce9ff),
            Look::Quiet => (WHITE, BLUE, WHITE, LIGHT),
            Look::Danger => (0xffeeee, RED, 0xf8cece, 0xffdddd),
        };
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .min_w(px(0.))
            .h(px(34.))
            .px(px(12.))
            .rounded(px(7.))
            .border_1()
            .border_color(rgb(border))
            .bg(rgb(bg))
            .font_weight(FontWeight::MEDIUM)
            .when(!enabled, |e| e.opacity(0.44))
            .when(enabled, |e| {
                e.cursor_pointer()
                    .hover(move |s| s.bg(rgb(hover)))
                    .on_click(cx.listener(move |v, _, _, cx| v.act(a, cx)))
            })
            .child(line(title, fg).when(matches!(a, Action::Page(Page::Devices)), |e| e.truncate()))
    }
    fn sidebar(&self, cx: &Context<Self>) -> gpui::Stateful<Div> {
        let d = &self.state;
        let edit = d.editable();
        let choose = |yes| if yes { Look::Chosen } else { Look::Plain };
        let device = d
            .device()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "选择打印机".into());
        let paper = if let Some(m) = &d.media {
            format!("{}   ·   {}", m.local, d.mode.label())
        } else {
            match d.busy {
                Busy::Paper => "正在检测纸张…",
                Busy::Devices => "正在查找打印机…",
                _ => "未匹配到 A4 纸张",
            }
            .into()
        };
        let group = |s| col().gap(px(8.)).flex_shrink_0().child(label(s));
        col()
            .id("settings")
            .w(px(315.))
            .h_full()
            .overflow_y_scroll()
            .flex_shrink_0()
            .bg(rgb(WHITE))
            .border_r_1()
            .border_color(rgb(LINE))
            .p(px(20.))
            .gap(px(17.))
            .child(heading("打印设置").flex_shrink_0())
            .child(
                group("图纸文件夹").child(
                    row()
                        .justify_between()
                        .child(
                            line(
                                path_label(&d.folder, "尚未选择"),
                                if d.folder.is_some() { INK } else { SOFT },
                            )
                            .truncate()
                            .flex_1()
                            .text_size(px(12.)),
                        )
                        .child(Self::button(
                            cx,
                            "folder",
                            "浏览",
                            Look::Plain,
                            edit,
                            Action::Pick(Pick::Folder),
                        )),
                ),
            )
            .child(rule())
            .child(
                group("打印机")
                    .child(
                        row()
                            .child(div().flex_1().min_w(px(0.)).child(Self::button(
                                cx,
                                "devices",
                                device,
                                Look::Plain,
                                edit,
                                Action::Page(Page::Devices),
                            )))
                            .child(Self::button(
                                cx,
                                "refresh",
                                "刷新",
                                Look::Quiet,
                                edit,
                                Action::Refresh,
                            )),
                    )
                    .child(
                        row()
                            .child(dot(if d.media.is_some() { GREEN } else { 0xdf9418 }))
                            .child(line(paper, SOFT).truncate().text_size(px(12.))),
                    ),
            )
            .child(
                group("纸张方向").child(
                    row().children(
                        [
                            ("auto", Orientation::Auto),
                            ("land", Orientation::Landscape),
                            ("port", Orientation::Portrait),
                        ]
                        .into_iter()
                        .map(|(id, o)| {
                            div().flex_1().child(Self::button(
                                cx,
                                id,
                                o.label(),
                                choose(d.orientation == o),
                                edit,
                                Action::Direction(o),
                            ))
                        }),
                    ),
                ),
            )
            .child(
                group("打印颜色").child(
                    row()
                        .child(div().flex_1().child(Self::button(
                            cx,
                            "mono",
                            "黑白",
                            choose(d.mono),
                            edit,
                            Action::Mono(true),
                        )))
                        .child(div().flex_1().child(Self::button(
                            cx,
                            "color",
                            "彩色",
                            choose(!d.mono),
                            edit,
                            Action::Mono(false),
                        ))),
                ),
            )
            .child(rule())
            .child(
                group("AutoCAD  核心程序").child(
                    row()
                        .child(
                            line(
                                path_label(&d.engine, "未找到 accoreconsole.exe"),
                                if d.engine.is_none() { RED } else { INK },
                            )
                            .truncate()
                            .flex_1()
                            .text_size(px(12.)),
                        )
                        .child(Self::button(
                            cx,
                            "engine",
                            "浏览",
                            Look::Plain,
                            edit,
                            Action::Pick(Pick::Engine),
                        )),
                ),
            )
            .child(
                col()
                    .bg(rgb(CLOUD))
                    .rounded(px(8.))
                    .p(px(12.))
                    .gap(px(5.))
                    .flex_shrink_0()
                    .child(line("A4    /    210 × 297 mm", INK).font_weight(FontWeight::SEMIBOLD))
                    .child(
                        line("模型空间   ·   范围   ·   布满图纸   ·   居中", SOFT)
                            .text_size(px(12.)),
                    ),
            )
    }
    fn entry(&self, i: usize) -> Div {
        let d = &self.state;
        let (state, color, sec) = if d.current == Some(i) {
            ("打印中", BLUE, "…".to_owned())
        } else if let Some(r) = &d.rows[i] {
            (
                r.status.label(),
                match r.status {
                    Status::Ok => GREEN,
                    Status::Cancelled => SOFT,
                    _ => RED,
                },
                format!("{:.1} s", r.seconds),
            )
        } else {
            ("待打印", SOFT, "—".to_owned())
        };
        row()
            .w_full()
            .h(px(42.))
            .px(px(16.))
            .border_b_1()
            .border_color(rgb(CLOUD))
            .bg(rgb(if d.current == Some(i) { LIGHT } else { WHITE }))
            .child(cell(format!("{:02}", i + 1), 36., SOFT))
            .child(line(name(&d.files[i]), INK).flex_1().truncate())
            .child(cell(sec, 65., SOFT))
            .child(cell(state, 66., color))
    }
    fn content(&self, cx: &Context<Self>) -> Div {
        let d = &self.state;
        let edit = d.editable();
        let base = col()
            .flex_1()
            .min_h(px(0.))
            .overflow_hidden()
            .bg(rgb(WHITE))
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(LINE));
        let top = row()
            .h(px(56.))
            .px(px(16.))
            .justify_between()
            .flex_shrink_0();
        match d.page {
            Page::Devices => base
                .child(top.child(heading("选择打印机")).child(Self::button(
                    cx,
                    "back",
                    "返回",
                    Look::Quiet,
                    true,
                    Action::Back,
                )))
                .child(rule())
                .when(d.devices.is_empty(), |e| {
                    e.child(line("未找到设备，请连接打印机后刷新", SOFT).p(px(20.)))
                })
                .child(
                    col()
                        .id("devices-list")
                        .flex_1()
                        .overflow_y_scroll()
                        .children(d.devices.iter().enumerate().map(|(i, p)| {
                            row()
                                .id(("printer", i))
                                .flex_shrink_0()
                                .p(px(16.))
                                .border_b_1()
                                .border_color(rgb(LINE))
                                .when(edit, |el| {
                                    el.cursor_pointer().hover(|s| s.bg(rgb(CLOUD))).on_click(
                                        cx.listener(move |v, _, _, cx| {
                                            v.act(Action::Device(i), cx)
                                        }),
                                    )
                                })
                                .child(dot(if Some(i) == d.selected { BLUE } else { LINE }))
                                .child(line(p.name.clone(), INK).flex_1().truncate())
                                .child(line(p.port.clone(), SOFT).max_w(px(160.)).truncate())
                        })),
                ),
            Page::Confirm => {
                let n = if d.sample { 1 } else { d.files.len() };
                let desc = if d.sample {
                    "测试失败时会用 ActiveX 再试一次，可能重复出纸。"
                } else {
                    "每张单独提交，失败或超时后继续。整批包含试打过的图纸。"
                };
                let target = if d.sample {
                    d.files[0].display().to_string()
                } else {
                    d.folder.as_ref().unwrap().display().to_string()
                };
                base.child(
                    top.child(heading(if d.sample {
                        "确认测试打印"
                    } else {
                        "确认批量打印"
                    }))
                    .child(tag(format!("{n} 张"), BLUE, LIGHT)),
                )
                .child(rule())
                .child(
                    col()
                        .id("review")
                        .flex_1()
                        .overflow_y_scroll()
                        .gap(px(15.))
                        .p(px(22.))
                        .child(label("图纸来源"))
                        .child(target)
                        .child(label("打印机"))
                        .child(d.device().unwrap().name.clone())
                        .child(label("打印参数"))
                        .child(format!(
                            "A4   /   {}   /   {}   /   范围   /   布满图纸",
                            d.orientation.label(),
                            if d.mono { "黑白" } else { "彩色" }
                        ))
                        .child(
                            div()
                                .bg(rgb(0xfff6e6))
                                .text_color(rgb(0x885009))
                                .p(px(14.))
                                .rounded(px(7.))
                                .child(desc),
                        ),
                )
            }
            Page::Log => base
                .child(top.child(heading("运行日志")).child(Self::button(
                    cx,
                    "queue",
                    "返回队列",
                    Look::Quiet,
                    true,
                    Action::Page(Page::Queue),
                )))
                .child(rule())
                .child(
                    col()
                        .id("logs")
                        .flex_1()
                        .overflow_y_scroll()
                        .p(px(14.))
                        .gap(px(9.))
                        .children(d.notes.iter().map(|s| {
                            div()
                                .flex_shrink_0()
                                .text_size(px(12.))
                                .text_color(rgb(INK))
                                .child(s.clone())
                        })),
                ),
            Page::Queue => {
                let base = base
                    .child(
                        top.child(row().child(heading("打印队列")).child(tag(
                            format!("{} 张", d.files.len()),
                            BLUE,
                            LIGHT,
                        )))
                        .child(Self::button(
                            cx,
                            "notes",
                            "运行日志",
                            Look::Quiet,
                            true,
                            Action::Page(Page::Log),
                        )),
                    )
                    .child(rule());
                if d.files.is_empty() {
                    base.child(
                        col()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .gap(px(12.))
                            .child(
                                col()
                                    .w(px(66.))
                                    .h(px(78.))
                                    .p(px(9.))
                                    .gap(px(7.))
                                    .rounded(px(8.))
                                    .bg(rgb(LIGHT))
                                    .border_1()
                                    .border_color(rgb(0xbcd1fc))
                                    .child(div().w(px(30.)).h(px(3.)).bg(rgb(0x86aafa)))
                                    .child(div().w(px(44.)).h(px(3.)).bg(rgb(0x86aafa)))
                                    .child(tag("DWG", WHITE, BLUE).px(px(3.)).text_center()),
                            )
                            .child(heading(if d.busy == Busy::Scanning {
                                "正在读取图纸"
                            } else {
                                "拖入文件夹或 DWG 图纸"
                            }))
                            .child(line("将按文件名排序，仅打印所在目录的图纸", SOFT))
                            .child(Self::button(
                                cx,
                                "pick-first",
                                "选择图纸文件夹",
                                Look::Chosen,
                                edit,
                                Action::Pick(Pick::Folder),
                            )),
                    )
                } else {
                    base.child(
                        row()
                            .px(px(16.))
                            .h(px(36.))
                            .flex_shrink_0()
                            .bg(rgb(CLOUD))
                            .text_size(px(12.))
                            .child(cell("序号", 36., SOFT))
                            .child(line("文件名", SOFT).flex_1())
                            .child(cell("耗时", 65., SOFT))
                            .child(cell("状态", 66., SOFT)),
                    )
                    .child(
                        uniform_list(
                            "drawings",
                            d.files.len(),
                            cx.processor(|v, range: Range<usize>, _, _| {
                                range.map(|i| v.entry(i)).collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(self.scroll.clone())
                        .flex_1()
                        .min_h(px(0.)),
                    )
                }
            }
        }
    }
    fn footer(&self, cx: &Context<Self>) -> Div {
        let d = &self.state;
        let edit = d.editable();
        let f = row()
            .h(px(70.))
            .px(px(22.))
            .bg(rgb(WHITE))
            .border_t_1()
            .border_color(rgb(LINE))
            .flex_shrink_0()
            .child(Self::button(
                cx,
                "open-log",
                "打开日志",
                Look::Plain,
                d.log_path.is_some(),
                Action::Log,
            ))
            .child(Self::button(
                cx,
                "open-results",
                "查看 CSV",
                Look::Plain,
                d.csv.is_some(),
                Action::Csv,
            ))
            .child(div().flex_1());
        if d.page == Page::Confirm {
            f.child(Self::button(
                cx,
                "return",
                "返回修改",
                Look::Plain,
                true,
                Action::Back,
            ))
            .child(Self::button(
                cx,
                "confirm",
                "确认并打印",
                Look::Primary,
                true,
                Action::Start,
            ))
        } else if d.busy == Busy::Printing {
            f.child(line("已提交的任务无法撤回", SOFT))
                .child(Self::button(
                    cx,
                    "cancel",
                    if d.stopping() {
                        "正在取消"
                    } else {
                        "取消打印"
                    },
                    Look::Danger,
                    !d.stopping(),
                    Action::Stop,
                ))
        } else {
            f.child(Self::button(
                cx,
                "test",
                "测试打印",
                Look::Plain,
                edit,
                Action::Test,
            ))
            .child(Self::button(
                cx,
                "start",
                "开始打印",
                Look::Primary,
                edit,
                Action::Batch,
            ))
        }
    }
}
impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.watch(cx);
        let d = &self.state;
        let fraction = d.done as f32 / d.total.max(1) as f32;
        let color = match d.last_ok {
            Some(true) => GREEN,
            Some(false) => RED,
            None => BLUE,
        };
        let progress = col()
            .gap(px(10.))
            .flex_shrink_0()
            .child(
                row()
                    .child(dot(color))
                    .child(line(d.status.clone(), INK).flex_1().truncate())
                    .child(line(format!("{} / {}", d.done, d.total), SOFT).flex_shrink_0()),
            )
            .child(
                div().w_full().h(px(5.)).bg(rgb(LINE)).rounded_full().child(
                    div()
                        .h_full()
                        .w(relative(fraction))
                        .bg(rgb(color))
                        .rounded_full(),
                ),
            );
        col()
            .size_full()
            .font_family("Microsoft YaHei UI")
            .text_size(px(14.))
            .text_color(rgb(INK))
            .bg(rgb(CLOUD))
            .on_drop(cx.listener(|v, files: &ExternalPaths, _, cx| {
                if let Some(path) = files.paths().first()
                    && v.state.editable()
                {
                    v.state.picked(Pick::Folder, path.clone());
                    cx.notify();
                }
            }))
            .child(
                row()
                    .h(px(62.))
                    .flex_shrink_0()
                    .px(px(22.))
                    .bg(rgb(INK))
                    .gap(px(12.))
                    .child(
                        tag("A4", WHITE, BLUE)
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(16.)),
                    )
                    .child(
                        line(PRODUCT, WHITE)
                            .text_size(px(19.))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(line("图纸批量打印", 0xb9c9e0))
                    .child(div().flex_1())
                    .child(line("AutoCAD Core Console", 0xb9c9e0).text_size(px(12.))),
            )
            .child(
                row()
                    .items_start()
                    .flex_1()
                    .min_h(px(0.))
                    .gap(px(0.))
                    .child(self.sidebar(cx))
                    .child(
                        col()
                            .flex_1()
                            .h_full()
                            .p(px(20.))
                            .gap(px(18.))
                            .child(self.content(cx))
                            .child(progress),
                    ),
            )
            .child(self.footer(cx))
    }
}
