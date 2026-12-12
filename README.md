# AutoCAD 图纸批量打印工具（A4 / Extents / Fit）

> 本项目制作于 **DeepSeek 4.1 Flash**。

单文件 Python + Tkinter 图形界面小工具，零第三方依赖。选择一个文件夹，把其中所有
`.dwg`（不递归子目录）按 **A4 / Extents / Fit** 直接发送到物理打印机出纸。

核心机制：**逐图单进程**。每张 `.dwg` 起一个独立进程，跑完退出再下一张。优先使用
AutoCAD 官方无界面核心 **accoreconsole.exe**（不弹窗、启动快、天然无多文档切换问题），
找不到时自动回退到完整版 **acad.exe**（同样逐图单进程兜底）。

- 平台：Windows + AutoCAD 2022+（理论兼容 2016+，见「已知限制」）
- 单张打开/打印失败自动跳过并记录日志，不中断整批
- 打印完成语义 = 提交到 Windows 打印队列即可，不等物理出纸

---

## 一、获取程序

### 方式 1：直接下载成品 exe（推荐，免 Python 环境）

到本仓库的 **Releases** 页下载 `CadBatchPrint.exe`：
https://github.com/JamesLeeLz/CadBatchPrint/releases

下载后直接双击运行，无需安装 Python。可复制到任意 Windows 机器（已装 AutoCAD）使用。

### 方式 2：用 Python 源码运行（需已安装 Python 3.7+，无需第三方库）

```bat
python cad_batch_print.py
```

### 方式 3：自行打包成单 exe

先安装 PyInstaller，再执行：

```bat
pip install pyinstaller
pyinstaller --noconfirm --clean --onefile --windowed --name CadBatchPrint cad_batch_print.py
```

产物在 `dist\CadBatchPrint.exe`。

> 说明：`--windowed` 表示无控制台窗口；日志全部写入文件，不依赖控制台输出。

---

## 二、文件清单

| 文件 | 说明 |
|------|------|
| `cad_batch_print.py` | 主程序（单文件，可直接运行） |
| `README.md` | 本说明 |

成品 `CadBatchPrint.exe` 在 Releases 页发布，不入库。

---

## 三、使用步骤

1. 打开工具，确认「打印引擎」与两个程序路径已自动识别：
   - 引擎默认「自动（accoreconsole 优先）」，找不到 accoreconsole 会自动回退 acad.exe；
   - 若路径为空，可点对应「浏览…」手动选择 `accoreconsole.exe` 或 `acad.exe`。
2. 点「刷新打印机」，从下拉框选择目标物理打印机（含网络打印机）。
   - 选择后会自动检测该打印机的 A4 纸张精确名；若提示「未匹配到 A4」，说明该打印机不支持 A4，需更换。
3. 选择「纸张方向」（横向/纵向），勾选是否「黑白打印（monochrome.ctb）」。
4. 点「选择…」选择包含 `.dwg` 的文件夹。
5. **强烈建议先点「测试打印」**：会用第一张图（或手动选一张）走一遍完整流程。
   - 若 `-PLOT` 路径失败，工具会自动切换到 ActiveX 路径重试；成功后后续批量自动沿用该路径。
6. 点「开始打印」开始批量打印，可随时「取消」。
7. 结束后点「打开日志/结果」查看 CSV 结果与日志。

---

## 四、日志与结果文件位置

- 日志：`%APPDATA%\CadBatchPrint\logs\batch_<时间戳>.log`
- 结果：`%APPDATA%\CadBatchPrint\results\result_<时间戳>.csv`

CSV 列为：`文件名,状态,耗时(秒),原因`。状态取值：`OK / FAIL / TIMEOUT / CANCELLED`。

---

## 五、已知限制

1. **仅支持 A4、Extents、Fit、直接出纸**，需求固定，未做其它纸张/范围选项。
2. **不递归子目录**：只打印所选文件夹顶层 `.dwg`。
3. **accoreconsole 打印到物理打印机（非 PDF）在部分版本/驱动下可能受限**：accoreconsole
   本身支持打印，但个别打印机驱动依赖 GUI 会话或弹窗，可能导致无输出或失败。遇到此类
   情况，请把引擎切到「acad.exe」兜底重试（见常见问题 8）。
4. **accoreconsole 无 GUI，含 OLE 对象的图纸可能打印不出 OLE 内容**：OLE（如嵌入的
   Excel 表格 / Word 文档）依赖宿主应用与界面上下文，无界面核心下可能无法渲染。
   此类图纸建议用 acad.exe 引擎打印。
5. **`-PLOT` 提示序列随 AutoCAD 版本略有差异**：本工具使用经典逐行模板。若测试打印出现
   「sentinel 未生成」或批量出现「sentinel 未生成 / 超时」，请先用「测试打印」让工具
   自动切换到 ActiveX 备选路径；或按目标版本微调 `build_plot_script()` 内的提示应答序列。
6. **短路径依赖**：图纸路径通过 `GetShortPathNameW` 取 8.3 短名传给 `/i` 或启动参数。
   若系统关闭了 8.3 短名生成且路径含空格，请保证路径无空格（见常见问题 6）。
7. **ActiveX 路径的 `CanonicalMediaName` 期望规范名**（如 `A4`），工具通过 `EnumForms`
   按尺寸匹配取得；非英文驱动的本地化名可能无法精确对应，ActiveX 为「尽力而为」备选。
8. **单张图纸挂起只会拖住这一张**：由于逐图单进程，某张图弹出模态对话框（缺外部参照 /
   需恢复 / 需人工应答）导致卡住，会触发单图超时兜底（accoreconsole 默认 60 秒、
   acad.exe 默认 120 秒）强制结束该进程，随后继续下一张，不再像旧版拖住整批。
   仍建议尽量保证图纸无外部参照缺失、无恢复提示。

---

## 六、常见问题（FAQ）

### 1. 打印机名不匹配 / `-PLOT` 报无效纸张
- 下拉框里的名称来自系统 `EnumPrinters`，出图脚本用的正是该名称，一般一致。
- 若手工在脚本里换过打印机名，请以工具下拉框显示的为准（含网络前缀 `\\server\printer`）。

### 2. A4 名匹配失败（提示「该打印机可能不支持 A4」）
- 工具按 `DC_PAPERSIZE` 精确匹配 210×297mm，其次名称含 `A4`。若驱动只提供
  `ISO A4 (210.00 x 297.00 MM)` 之类名称，属正常，会命中。
- 仍失败时，说明该打印机驱动确实未声明 A4，请换打印机或在驱动里启用 A4 纸张。

### 3. 缺字体卡住 / 某张图长时间无响应
- 脚本已设置 `FONTALT simplex.shx` 作为替代字体，避免缺字体弹窗。
- 若图纸含外部参照(xref)缺失、代理对象、或需人工应答的提示，仍可能卡住。
  逐图单进程下，该张图会触发单图超时（accoreconsole 60 秒 / acad.exe 120 秒）
  被强制结束并跳过，不影响后续图纸。

### 4. 全部失败 / sentinel 未生成
- 最常见原因是 `-PLOT` 提示序列与目标 AutoCAD 版本不匹配导致脚本失步。
  用「测试打印」让其自动切换 ActiveX 路径；若 ActiveX 也失败，见下一条。
- 若使用 accoreconsole 引擎失败，也可能是「物理打印受限」或「OLE 对象」问题，
  请切到 acad.exe 引擎再试。

### 5. 未找到 accoreconsole.exe
- 部分精简版 / 个别版本不带 accoreconsole.exe。工具会自动回退到同目录下的
  `acad.exe`（完整版兜底），无需手工处理；也可在界面「打印引擎」里手动切到 acad.exe。

### 6. 短路径获取失败（含空格路径问题）
- 脚本写到 `%SystemRoot%\Temp`（无空格）。若图纸所在路径含空格且 8.3 短名被禁用，
  可把图纸移动到无空格的目录，或在组策略/注册表开启 8.3 短名生成。

### 7. 取消后进程仍在
- 「取消」会 `taskkill /T /F` 结束当前进程树；极少数情况子进程残留，可到任务管理器
  手动结束 `accoreconsole.exe` / `acad.exe`。

### 8. accoreconsole 出纸无内容 / 打印不出来
- 优先确认打印机驱动是否依赖 GUI 会话。可先在完整版 acad.exe 下「测试打印」一张，
  若 acad.exe 正常而 accoreconsole 失败，则属于 accoreconsole 物理打印受限，
  把引擎切到 acad.exe 兜底。
- 含 OLE 对象的图纸请改用 acad.exe 引擎。

### 9. 双击 exe 无反应
- 确认目标机已安装 AutoCAD 2022+，且工具内两个引擎路径正确。
- 查看 `%APPDATA%\CadBatchPrint\logs\` 下日志定位问题。

---

## 七、备注（供二次开发）

- 出图核心已从「单次启动、脚本内多文档顺序打印」改为「**逐图单进程**」：
  `plot_one()` 每张图起一个独立进程，`plot_many()` 顺序循环调用并汇总结果。
  这从根本上规避了旧版 `vla-put-activedocument` + `-PLOT` 多文档切换导致的命令错乱。
- 引擎定位：`find_accoreconsole_exe()` 定位无界面核心，`find_acad_exe()` 定位完整版，
  `detect_engines()` 一次性探测两者。
- 单图出图两条路径：`build_plot_script()`（`-PLOT`，主）与 `build_activex_script()`
  （ActiveX，备），由 `use_activex` 切换；两者均已按引擎参数化。
- **quit 应答差异**：accoreconsole 用 `(command "._quit" "_y")`（放弃修改退出），
  完整版 acad 用 `(command "._quit" "_n")`（不保存退出）。见 `QUIT_ANSWER` 常量，
  参考 GitHub hwdemtv/batchplot-plugin。
- 系统变量 `FILEDIA/CMDDIA/ATTDIA/FONTALT/BACKGROUNDPLOT` 在脚本开头保存、结尾恢复，
  避免污染用户 AutoCAD 配置。
- 本地自测：`python cad_batch_print.py --selftest` 验证脚本结构、引擎 quit 差异与
  引擎探测（不连 AutoCAD，也不真出纸）。
