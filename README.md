# CadBatchPrint 2.1

Windows 上的 AutoCAD 图纸批量打印工具。选择 DWG 文件或文件夹和一台打印机，即可按文件名自然顺序将队列中的图纸 打印到 A4 纸上。每张图使用独立的 AutoCAD Core Console 进程，无需切换已打开的 AutoCAD 文档。

**[下载已发布的 Windows x64 版（v2.1）](https://github.com/JamesLeeLz/CadBatchPrint/releases/download/v2.1/CadBatchPrint-v2.1-Windows-x64.zip)** · [版本记录](https://github.com/JamesLeeLz/CadBatchPrint/releases)

> 以下文件多选功能需从本源码包构建，已发布的 v2.1 安装包尚未包含此改动。

## 使用方法

需要 Windows x64、包含 `accoreconsole.exe` 的 AutoCAD 和支持 A4 的打印机。运行下载包中的程序无需安装 Rust 或 Python。

1. 解压整个 ZIP，双击 `CadBatchPrint.exe`。如果未自动找到 AutoCAD 核心程序，点“浏览”选择安装目录中的 `accoreconsole.exe`。
2. 选择打印机并检查 A4 纸张状态。找不到设备时点击“刷新”。
3. 点击“选择文件”或拖入一张或多张 DWG，只将选中的图纸放入队列。点击“选择文件夹”或单独拖入一个文件夹，加载该目录全部 DWG，不进入子目录。每次成功选择都会替换原队列。
4. 选择自动、横向或纵向，以及黑白或彩色。默认自动方向、黑白。使用模型空间、范围、布满图纸、居中。黑白模式需要 `monochrome.ctb`。
5. 先点“测试打印”，检查第一张的实际输出。队列为空时可单独选择一张 DWG 试打。
6. 点“开始打印”，核对张数和目标设备。仅文件夹模式会重新扫描目录，文件模式只打印已选图纸，再确认。批量包括试打过的第一张。

## 2.1 更新

- 桌面端和命令行按文件名中的数字大小排列图纸，打印顺序为 `2.dwg`、`20.dwg`、`100.dwg`。多段编号也会逐段比较，例如 `图2-3.dwg` 排在 `图2-10.dwg` 前面。

## 2.0 更新

- 使用 Rust 和 GPUI 重写桌面端，新增逐张队列、运行日志和打印前确认。修复了设置栏标题和空队列提示只显示省略号的问题。
- 后台扫描图纸并检测纸张。按需渲染列表，支持运行中取消，分开统计成功、失败、超时和取消。
- 提供共用打印核心的命令行程序。仓库保留旧版 `cad_batch_print.py`，便于仍在使用 Python 版的用户查阅。

## 打印结果和限制

- 每次执行最多 60 秒。批量任务会跳过失败或超时的图纸，取消不会撤回已提交到打印机的任务。
- 试打先使用 `-PLOT`。失败或超时后会尝试一次 ActiveX，成功后本次会话的后续批量将沿用该方式。若第一次已出纸但程序未收到完成标记，重试可能重复打印。
- `OK` 表示引擎正常退出且脚本写入完成标记，程序无法确认纸张是否已输出。驱动弹窗、缺失外部参照、OLE 对象和不同版本的 AutoCAD 提示序列均可能影响打印。
- 在“打开日志”和“查看 CSV”中可查阅记录。日志和批量 CSV 分别位于 `%APPDATA%\CadBatchPrint\logs` 和 `%APPDATA%\CadBatchPrint\results`。

## 命令行

在解压目录运行以下命令。传入单张 DWG 路径时命令行版只处理该文件。按提示选择设备和设置，输入 `Y` 可试打，输入 `PRINT` 才会批量提交。运行时按 Ctrl+C 取消。

```powershell
.\bin\cad-print-cli.exe --version
.\bin\cad-print-cli.exe --selftest
.\bin\cad-print-cli.exe --list
.\bin\cad-print-cli.exe "D:\图纸"
```

## 从源码构建

安装 Rust stable（x86_64-pc-windows-msvc）、Visual Studio 2022 C++ Build Tools 和带 x64 `fxc.exe` 的 Windows SDK。建议使用较短的项目路径。首次构建图形版需要下载 GPUI 等依赖。

```powershell
.\Build.cmd
.\dist\CadBatchPrint.exe
```

脚本会自动寻找着色器编译器，也可通过 `GPUI_FXC_PATH` 指定其绝对路径。优先使用本地缓存，下载失败时会尝试本机 7890 端口的 HTTP 和 SOCKS5 代理。代理仅在下载步骤生效。只构建命令行版可运行 `.\Build.cmd core`。

```powershell
cargo test --locked --offline --manifest-path core/Cargo.toml
```

核心测试会临时编译模拟引擎，覆盖失败续打、超时、取消、CSV 和界面状态等逻辑，不会向打印机发送任务。

## License

[MIT](LICENSE)
