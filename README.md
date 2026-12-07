# 桌匣 DeskNest

Windows 10/11 桌面图标聚合悬浮框，采用 macOS 风格的深色不透明界面：Finder 式分类侧栏、SF 风格分类图标、启动台式图标网格和 Dock 式悬停放大。按分类收纳文件与快捷方式；拖入会真实移动文件，拖出默认移动，按住 Ctrl 拖出则复制。

## 功能

- macOS 风格深色不透明悬浮框，默认始终置顶，可移动、缩放并记住位置；右上角可折叠为标题栏。
- 图标默认跟随 Windows 桌面图标大小；Ctrl+滚轮可缩放图标，右键可恢复跟随桌面。
- 左上角按钮可收起/展开分类侧栏；右上角提供最小化和整窗折叠为标题栏。
- 窗口靠近屏幕边缘时可自动隐藏为 5px 触发条，移动鼠标到屏幕边缘自动展开；托盘菜单可关闭此功能。
- 右键分类或空白区域可按名称、类型、添加时间自动排列。
- “常用”显示全部图标；工具、游戏、文件会根据快捷方式/文件类型自动归类，点击各分类只看对应图标。可新增、改名、换色、排序和删除。
- 支持拖入任意本地文件、文件夹、`.lnk`、`.url`、`.exe`。
- 支持 Ctrl / Shift 多选，批量换分类、拖出或删除。
- 从桌匣拖到桌面或任意资源管理器目录；目标接受移动后才从桌匣移除。
- 删除操作进入 Windows 回收站，不直接永久删除。
- 关闭后驻留托盘；首次运行默认开启开机启动，可在托盘菜单关闭。
- 单实例运行，重复启动会唤起已有窗口。

## 权限说明

桌匣需要移动 Windows 桌面上的真实文件，因此便携版程序声明为管理员权限运行。双击启动时请在 UAC 提示中选择“是”。这与 macOS Dock 的普通权限不同，是因为 Windows 默认限制普通进程修改桌面目录。

## 运行

开发环境：

```powershell
python -m venv .venv
.\.venv\Scripts\python.exe -m pip install -r requirements.txt
.\.venv\Scripts\python.exe run.py
```

打包：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\build_portable.ps1
```

产物位于 `dist\DeskNest\`，同时生成 `dist\DeskNest-v1.0.0-win-portable.zip`。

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
