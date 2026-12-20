# 桌匣 DeskNest — 进度交接

> 版本 0.2.0（Rust / GPUI Kit 主干）。基线提交：`7c8e09f`（2026-12-20 00:31）。
> 下面最新一条记录的是 `7c8e09f` 之后的工作区改动；本轮补做了格式 / clippy 清理并归档提交。

## 2026-12-20 · GPUI 移植第二批：vault 核心 + Win32 能力层（WIP，未接视图）

上一提交之后，继续把 Python 版（`src/desknest/`）的收纳 / 整理逻辑与壳能力搬到 Rust；**只落到底层，UI 尚未接线，用户可见行为仍与 `7c8e09f` 相同**。

### 核心（crates/core）

- 新增 `vault.rs`：从旧版 `vault.py` 直接移植的仓库（vault）操作，平台细节通过 `VaultEnv` trait 注入。
  - 导入 `import_paths`：移入或复制进 `vault/<uuid>/`；跨卷失败回退为复制；失败清理半成品；`source_retained` 记录是否为复制；虚拟“常用”自动归类。
  - 保护 / 校验：拒绝磁盘根、DeskNest 数据目录本身、`WINDIR` / `ProgramFiles` / `ProgramFiles(x86)` / `ProgramData` 及其子路径，以及符号链接 / 目录联接；不把数据目录内文件再收进来。
  - 移出 `move_items_to`：目标冲突支持覆盖 / 自动改名 / 报 Conflict；成功才删记录并清理空目录。`finalize_external_move`：拖出后文件仍在仓库的保留并返回 warning，已不在的清理记录。`reconcile` 核对缺失项，未登记的 vault 顶层目录只报告不改动。
  - 回收站删除 `delete_to_recycle_bin`：通过 `VaultEnv::recycle`，逐项返回成功 / 失败；`remove_missing_records` 清理 `missing` 记录。
  - 分类：新增 / 改名 / 换色 / 排序 / 删除并迁移到承接分类（虚拟“常用”不可删、至少保留一个分类、重编号）。
  - 图标项：拖动 / 跨分类移动 / 批量移动（移到“常用”= 固定）/ 固定与取消固定 / 按名称、类型、添加时间排序 / 改名 / 图标缓存路径。
  - 自动归类规则从旧版搬来（软件 / 工具 / 游戏 / 文件 / AI，`.lnk` / `.url` 看目标），并含 `reclassify_tools_as_software`、`seed_new_default_categories`、`auto_classify_legacy_items` 等一次性迁移。
- 新增 `commands.rs`：`TrayState`、`TrayCommand`（ToggleWindow、ShowWindow、ToggleTopmost、ToggleAutostart、ToggleAutoHide、SetFavoritesLimit、OpenDataDir、Quit）、`DragOutcome`（Copy / Move / Canceled）。
- `store.rs`：`Store::save()` 把内存状态写回最新 `data.json`，保留 Python 版 / 其他进程的未知顶层键，原子写并保留 `.bak`；`update_state()` 改状态后保存。
- `theme.rs`：`CATEGORY_COLORS` 六色调色板、`format_hex_color`、`default_category_color`（新分类按现有数量轮换默认色）。

### Win32 能力层（crates/platform-win）

- 新增 `shell.rs`：单实例互斥量 + 唤起已有窗口的消息（`acquire_single_instance` / `notify_existing_instance` / `take_show_request`）、HKCU Run 开机启动读写、桌面 / 公共桌面目录、资源管理器显示、回收站（`SHFileOperationW`）、鼠标键状态、光标位置、所在显示器工作区、窗口显示 / 隐藏 / 置前 / 移动 topmost、`is_window_shown` 等。
- 新增 `vaultenv.rs`：`Win32VaultEnv` 实现 `VaultEnv`（桌面目录、`.lnk` / `.url` 目标、回收站、环境变量）。
- 新增 `drag.rs`：OLE 拖出 `drag_files_out(paths, copy_only)` —— `IDropSource` + `IDataObject` + `CF_HDROP` + `Preferred DropEffect`，返回 Copy / Move / Canceled；`copy_only` 时只允许 COPY。
- 新增 `icons.rs`：Shell 图标提取与缓存 —— `.lnk` / `.url` 图标源、`SHGetImageList`（jumbo / extra-large）取 256px 图标、32bpp DIB 绘制、裁剪 + 居中归一为 256×256 RGBA PNG、无图标写占位 PNG。
- 新增 `tray.rs`：`Shell_NotifyIconW` 托盘图标 + 原生右键菜单（显示 / 隐藏桌匣、始终置顶、开机启动、靠近边缘自动隐藏、常用显示数量 6 / 12 / 18 / 24、打开数据目录、退出桌匣）；菜单结果入队由视图 tick 取走（`take_tray_commands`），`update_tray_state` 同步勾选态。
- `lib.rs`：窗口子类过程接入托盘回调消息与单实例唤起消息；导出以上能力。
- 依赖：workspace 新增 `uuid`（v4）、`png`、`windows-core`，并按 COM / OLE、DataExchange、Memory、Registry、Shell 等用途补 `windows` features。

### 本轮验证与清理

- 本轮补做：`cargo fmt --all`；修 `vault.rs::expand_user` 的 clippy（collapsible_if）与 `icons.rs` 的 clippy（Default 重赋值、`chunks_exact` → `as_chunks`、`useless_vec`）。
- `cargo fmt --all -- --check` 通过。
- `cargo clippy --workspace --all-targets -- -D warnings` 通过。
- `cargo test --workspace` 通过 50 个：desknest 3、core 38、platform-win 9、ui 0。
- 新增测试：`icons.rs` 4 个（归一化居中 / 全透明拒绝 / resize 保色 / 占位 PNG）、`vaultenv.rs` 2 个（desktop_dirs 顺序、url_target）。**`vault.rs` 暂无单测**。
- 未重新构建 release，未重新打包；`dist/` 仍是 `7c8e09f` 的产物。

### 现状与下一步

- **尚未接到 UI**：`crates/ui/src/lib.rs`、`apps/desknest/src/main.rs` 本次未改，README 中“托盘菜单、边缘自动隐藏、拖入 / 拖出、右键、多选、单实例仍属 Python 版”的描述仍准确。
- 建议下一步：先给 `vault.rs` 补单测（导入移动 / 复制回退、保护路径、移出冲突、回收站失败、pin / sort / 分类删除迁移），再接 UI —— 拖入走 `Vault::import_paths`，拖出走 `drag_files_out` + `finalize_external_move`，删除走 `delete_to_recycle_bin`，分类 CRUD / 排序 / 重命名走对应 vault 方法；然后接图标提取缓存、托盘命令 tick、单实例唤起、右键 / 多选 / 边缘隐藏；最后 release 打包实机验收，再更新 README 的“GPUI 版目前包含”。

## 2026-12-20 · 基线：GPUI Kit 重写（提交 `7c8e09f`）

- 用 GPUI Kit 1.0 / windows-rs 把主干重写成 Rust workspace：`apps/desknest`（入口，GUI 子系统无控制台，build.rs 嵌图标 / 版本）、`crates/core`（模型、共享 `data.json` 的 Store、番茄钟状态机、时钟格式化）、`crates/platform-win`（无边框缩放、置顶、提示音 / 任务栏闪烁、DPI 定位）、`crates/ui`（GPUI 视图）。
- GPUI 版当前可用的用户功能：分类侧栏切换与收起、图标网格悬停放大、Ctrl+滚轮缩放图标、单击启动、标题栏实时时钟、置顶 / 最小化 / 折叠、可拖动缩放窗口并持久化位置、番茄闹钟面板。
- Python 版（`src/desknest/`，PySide6）仍保留在仓库，作为旧实现与行为参照；托盘、自动隐藏、拖入拖出、右键菜单、多选、单实例等尚未移植。
- 打包：`tools/build_portable.ps1` 产出 `dist/DeskNest/` 与 `dist/DeskNest-v0.2.0-win-portable.zip`。

## 常用验证

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
