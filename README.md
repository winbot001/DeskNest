# 桌匣 DeskNest

Windows 10/11 桌面图标聚合悬浮框，采用 macOS 风格的深色不透明界面：Finder 式分类侧栏、SF 风格分类图标、启动台式图标网格和 Dock 式悬停放大。按分类收纳文件与快捷方式；拖入会真实移动文件，拖出默认移动，按住 Ctrl 拖出则复制。

## 功能

- macOS 风格深色不透明悬浮框，默认始终置顶，可移动、缩放并记住位置；右上角可折叠为标题栏。
- 图标默认跟随 Windows 桌面图标大小；Ctrl+滚轮可缩放图标，右键可恢复跟随桌面。
- 左上角按钮可收起/展开分类侧栏；右上角提供最小化和整窗折叠为标题栏。
- 窗口靠近屏幕边缘时可自动隐藏为 5px 触发条，移动鼠标到屏幕边缘自动展开；托盘菜单可关闭此功能。
- 右键分类或空白区域可按名称、类型、添加时间自动排列。
- “常用”先显示手动固定的图标（右键“固定到常用”，固定项可拖动排序、可“从常用移除”），再按启动次数自动补足到 12 个（托盘菜单可改为 6/12/18/24）。软件、工具、游戏、文件会根据快捷方式目标和文件类型自动归类；AI 分类供手动归纳 AI 应用。长按侧栏分类后可拖动调整顺序；点击各分类只看对应图标。可新增、改名、换色、排序和删除。鼠标划过时，光标附近的图标按距离平滑放大（macOS Dock 式邻近放大），光标正下方的图标最大。
- 支持拖入任意本地文件、文件夹、`.lnk`、`.url`、`.exe`。
- 支持 Ctrl / Shift 多选，批量换分类、拖出或删除。
- 从桌匣拖到桌面或任意资源管理器目录；目标接受移动后才从桌匣移除。
- 删除操作进入 Windows 回收站，不直接永久删除。
- 关闭后驻留托盘；首次运行默认开启开机启动，可在托盘菜单关闭。
- 单实例运行，重复启动会唤起已有窗口。

## 权限说明

桌匣需要移动 Windows 桌面上的真实文件，因此便携版程序声明为管理员权限运行。双击启动时请在 UAC 提示中选择“是”。这与 macOS Dock 的普通权限不同，是因为 Windows 默认限制普通进程修改桌面目录。

## GPUI Kit 重写版（Rust）

当前主干已用 [GPUI Kit](https://crates.io/crates/gpui-kit)（Rust）重新构建，并在桌面图标收纳之外增加了**时间显示**（标题栏实时时钟）与**番茄闹钟**（专注 25 分钟 / 短休息 5 分钟 / 长休息 15 分钟，支持开始、暂停、继续、重置、跳过，阶段结束时提示音并闪烁任务栏）。

工作区结构：

- `apps/desknest`：程序入口（`#![windows_subsystem = "windows"]`，后台运行不弹控制台），`build.rs` 嵌入图标与版本信息
- `crates/core`：数据模型、存储（与 Python 版共用 `data.json`）、番茄钟状态机
- `crates/platform-win`：全部 Win32 调用（无边框窗口缩放、置顶、提示音、DPI 等）
- `crates/ui`：GPUI 视图

GPUI 版目前包含：分类侧栏（点击切换、收起/展开）、图标网格（悬停放大、Ctrl+滚轮缩放图标）、单击启动图标、标题栏时钟、置顶/最小化/折叠按钮、可拖动缩放的窗口并持久化位置（与 Python 版共用 `DeskNestData\data.json`），以及番茄闹钟面板。托盘菜单（显示/隐藏、始终置顶、开机启动、靠近边缘自动隐藏、常用显示数量、打开数据目录、退出）、边缘自动隐藏、拖入本地文件/文件夹、选中图标拖出（复制或移动）、右键菜单（图标：打开 / 编辑名称 / 在仓库中显示 / 固定到常用 / 移动到分类 / 移出到桌面 / 删除到回收站；分类：重命名 / 换色 / 自动排列 / 左右移动 / 删除并迁移图标；空白区：自动排列 / 图标大小跟随桌面）、Ctrl / Shift 多选与批量操作、新建分类对话框、单实例唤起也已移植到 GPUI 版。仍属 Python 版或尚未移植：网格内拖放排序、拖到侧栏分类、侧栏长按拖动排序、权限助手与管理员重启等。开机启动项需指向新的 `DeskNest.exe`（见下文）。

界面采用深色**磨砂玻璃**主题：标题栏、侧栏、番茄钟面板、弹窗和提示条是不同透明度的冷色玻璃叠层，背后是 Windows 11 的 DWM Acrylic（Transient）系统背景与深色模式。Acrylic 模糊需要 Windows 11 22H2 及以上，**并且要在「设置 → 个性化 → 颜色」里打开「透明效果」**；关闭透明效果或旧系统上会退化成灰色 / 半透明叠层（没有模糊）。这台机器已开启并生效。

![磨砂玻璃主题](docs/theme-glass-acrylic.png)

关闭窗口（标题栏右上角 ×、任务栏关闭或 Alt+F4）会先询问：**取消 / 最小化到托盘 / 退出程序**。Windows 11 默认可能把托盘图标收进任务栏 `^` 隐藏图标区；可在“设置 → 个性化 → 任务栏 → 其他系统托盘图标”里打开 DeskNest（这台机器上已设置为直接显示）。

![关闭确认](docs/close-choice-dialog.png)

开发进度、最近一次改动的范围与下一步交接见 [PROGRESS.md](PROGRESS.md)。

## 运行

GPUI 版（Rust，需要 stable 工具链）：

```powershell
cargo run --release -p desknest
```

旧版 Python 实现（PySide6）：

```powershell
python -m venv .venv
.\.venv\Scripts\python.exe -m pip install -r requirements.txt
.\.venv\Scripts\python.exe run.py
```

打包（Rust 版，可加 `-TargetDir <目录>` 指定 `CARGO_TARGET_DIR`，`-SkipBuild` 跳过编译）：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\build_portable.ps1
```

产物位于 `dist\DeskNest\`（`DeskNest.exe` 与 `assets\`），同时生成 `dist\DeskNest-v<版本>-win-portable.zip`。

## 数据位置

用户状态与文件仓库默认保存在 `%ProgramData%\DeskNest`；如果该目录不可写，会回退到 `%LOCALAPPDATA%\DeskNest` 或程序旁的 `DeskNestData`。

其中 `vault\` 保存实际移入的文件，`data.json` 与 `data.json.bak` 保存分类、排序、窗口位置等元数据。托盘菜单中的“打开数据目录”可直接定位。

程序路径变化后，下一次启动会自动修正开机启动路径。

## 使用提示

- 普通单击图标启动；Ctrl/Shift 单击只做多选，不会启动。
- 网格内拖动可排序，拖到左侧分类按钮可更换分类。
- 拖到资源管理器目标后，资源管理器自己的重名处理规则生效。
- 路径属于 Windows、Program Files、DeskNest 自身数据目录或磁盘根目录时会拒绝移入，避免危险操作。
- 公共桌面图标同样可拖入；权限不足时只拒绝该项，不影响同批其他文件。
