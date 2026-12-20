# 桌匣 DeskNest — 进度交接

> 版本 0.2.0（Rust / GPUI Kit 主干）。基线提交：`7c8e09f`（2026-12-20 00:31）。
> `7c8e09f` 之后依次为：`4f2ce9e`（vault / Win32 底层）、`e3eeb5b`（第二批记录）、`62be5db`（第三批 UI 接线）、磨砂玻璃主题、托盘可见性 / 关闭确认修复、磨砂玻璃生效设置、设置入口 / 玻璃不透明度、独立设置弹窗 / 透明度滑杆、拖入文件修复、拖入图标/落点修复，以及跨盘真实移动修复（见下）。

## 2026-12-20 · 去掉标题栏关闭按钮；唯一退出入口改为托盘右键菜单

- 用户截图指出标题栏右上的 `×`，要求去掉：“唯一退出入口是右键托盘图标的入口”。
- `crates/ui/src/lib.rs`：删除标题栏的 `btn-close`（`IconName::X`）、`open_close_dialog`、`Dialog::CloseChoice` 枚举及其自绘对话框（“取消 / 最小化到托盘 / 退出程序”）整段渲染；`confirm_dialog` 的对应分支一并删除。标题栏右侧现在只剩 pin / 最小化 / 折叠 / 设置齿轮，没有 ×。
- `WM_CLOSE`/`take_close_request` 不再弹确认：置 `self.dialog = None` 后 `self.hide_dock(cx)`，即 Alt+F4 / 系统关闭只把窗口收进托盘，**不会退出进程**。唯一退出入口是 `crates/platform-win/src/tray.rs` 的右键菜单项 `ID_QUIT` → “退出桌匣” → `TrayCommand::Quit` → `quit_app`（现有）；左键托盘图标仍是显示/隐藏。设置弹窗的 × / “完成”只关设置弹窗。
- README 更新：删除旧“关闭确认”说明/截图引用，写明无标题栏 ×、Alt+F4 只到托盘、唯一退出入口是右键托盘 → 退出桌匣。旧的 `docs/close-choice-dialog.png` / `close-autohidden-recovery.png` 不再被 README 引用。
- `fmt` / `clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`（60 项）全过。release 重新打包并启动；最终哈希见下。
- 重新打包并启动 release（PID 40392）：exe SHA-256 `D27458B512C86844C4F357861D7E5FD3081BF47323CA50F1305BD9A2B5ED639E`；zip 10,690,448 字节，SHA-256 `230056A8FF073AE7CF604B14245E10C4C41C3F4F49269C373DFFD0DF1AF56D10`。v0.2.0 Release 附件与 tag 同步更新到此次构建。

## 2026-12-20 · 修复“透明度 0%（显示完全不透明）仍有透色 / 颜色区分”

- 用户反馈 `glass_opacity=100`（滑块显示玻璃透明度 0%）时仍看到颜色区分。检查旧 alpha 公式：`t=1` 时 root_top `.462`、root_bottom `.338`、titlebar `.677`、sidebar `.554`、panel `.615`，toast `.84`、dialog `.90` —— 全都不到 1.0，所以实际上仍然透出 Acrylic 背景；滑块提示“完全不透明”不准确。
- 修复（`crates/ui/src/lib.rs`）：`glass_surface(default_alpha)` 与 `glass_overlay(default_alpha)` 改为分段曲线：`t≤0.65` 时保持原有效果（默认 65% 的视觉不变；主面板 `default_alpha` = .30/.22/.44/.36/.40，toast/dialog = .84/.90）；`t>0.65` 时线性混合到 `1.0`。`t=1.0`（玻璃透明度 0%）时 root 渐变两端、titlebar、sidebar、panel、toast、dialog 的 alpha 全部为 **1.0**，不再透出桌面背景。滑块提示文案改为“0% = 不透明（不显示桌面背景） · 100% = 全透明（只保留磨砂背景）”。
- 说明：完全透明与否只控制**背景玻璃层的透底**；界面仍会保留有意的配色区分——选中的分类行蓝色高亮、accent 蓝色按钮、分类彩色图标、以及各分区底色的细微深浅（titlebar #202125 / sidebar #222327 / root #1D1E22 等）。这些不是透明度泄漏。
- 验证：debug 测试 profile `glass_opacity=100` 截图 `opaque100.png` 显示窗口背景为纯深色（无壁纸颜色渗出），蓝色选中分类与 accent 按钮依然存在（设计如此）。`fmt` / `clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`（60 项）全过。
- 已重新打包并启动 release（PID 4472）：exe SHA-256 `69C4F5003A4A6BB53BBD7E61B0C19B6D1D370AFE48167F39F16432E45FEF1082`；zip 10,692,920 字节，SHA-256 `37357317BA9CB2C86FE5C21AF1AD23C1FAC1899136AAE0CC367D51D16833B311`。v0.2.0 Release 附件与 tag 将同步更新到这次构建。

## 2026-12-20 · 修复标题栏双 X + 设置弹窗打开时阻止自动隐藏

- **双 X**：把窗口设成 `WS_EX_TOOLWINDOW` 后，标题栏出现第二个“红色底 + 小 x”按钮，盖在我们自己的关闭按钮上。根因是 GPUI 的 Normal 窗口带 `WS_SYSMENU`，切到 tool window 后 Windows 会自己绘制经典关闭按钮。修复 `crates/platform-win/src/shell.rs::hide_from_taskbar`：同时清掉 `GWL_STYLE` 的 `WS_SYSMENU`（`style & !WS_SYSMENU.0`），和 exstyle 一起改后 `SetWindowPos(SWP_FRAMECHANGED)`。验证主窗口 `GWL_STYLE=0x14C70000`（`sysmenu=False`）、`exstyle=0x200180`（`tool=True`）；截图 `titlebar-fixed` 标题栏只剩我们自绘的 pin / 最小化 / 折叠 / 设置 / 单个 ×，红色系统 X 消失。
- **不会自动隐藏**：两个原因叠加。① 上次恢复真实数据时保留了当时为排障关掉的 `auto_hide_enabled=false`，用户随后在 12:06 自己把关掉/打开的开关重新打开（当前真实数据 `auto_hide_enabled=true`、x183 y0 width2033 height160）。② `auto_hide_tick` 里还留着 `|| self.settings_shared.borrow().open` 的旧守卫——那是设置还在主窗口内嵌模态时的逻辑；现在设置是独立窗口，打开设置时不该再暂停主窗口的自动隐藏。已去掉该子句，只在主窗口内有 `self.dialog` 模态时暂停。
- 验证：debug 测试 profile（auto_hide=true、窗口贴顶 y=0）启动后 `264,0,3072x365`，指针移到 (1900,1000) 后主窗口 auto-hide 成 `264,-246,...` / `264,-360,...`；齿轮打开的独立设置窗口可同时显示/保留。当前真实 profile 的 auto_hide 为 true。
- `fmt` / `clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`（60 项）全过。
- 最终重新打包并启动 release（PID 38484）：exe SHA-256 `6F3A3CB991FE4FCF9E657F2F6A46D1CBC2771CA0A5706E5254D3BD9455AA5B78`；zip 10,692,931 字节，SHA-256 `A7DF8977EF974D5BFEAFFDC8908CF45511EB743517A837DAFA94E8DA989A2898`。v0.2.0 Release 附件与 tag 将同步更新到这次构建（见 GitHub release）。

## 2026-12-20 · 按 Windows 资源管理器习惯的键盘快捷键

- 需求：“盒子里的所有快捷操作要跟随系统，比如 F2 是重命名”。在根视图加 `.on_key_down` → `DeskNestView::handle_key_down`（`KeyDownEvent.keystroke.key` 小写匹配、跳过 `is_held` 重复、Alt 组合不拦截）。在 tile 的 `on_tile_primary_down` 里 `window.focus(&self.focus_handle, cx)`，并在 `confirm_dialog` 结束、取消按钮（通用 dialog-cancel、CloseChoice “取消”）与 Esc 后恢复根焦点；重新打开后快捷键连续可用。
- 映射：
  - `F2` → `MenuCommand::RenameItem(第一个选中项)`（多选时同 Explorer 一样从第一个开始）；没有选择则 toast “请先选中一个图标”。
  - `Enter` → 对全部选中项调 `launch_item`（ShellExecute 异步，和单击同路径）。
  - `Delete` → `MenuCommand::Delete(selected_ids)` → 现有“删除到回收站”确认框；`Shift+Delete` 不提供永久删除，toast 提示用 Delete（安全）。
  - `Ctrl+A` → 全选当前分类；`Esc`（无对话框）→ 清除选择。
  - `F5` → `refresh_from_disk(true)`：`Vault::reconcile()` + `rebuild_items(true)`；从外部切回桌匣（`window.is_window_active()` 由 false→true，新增 `window_active` 字段）也会静默核对，防止 Ctrl+X 到 Explorer 粘贴后留下幽灵项。
  - `Ctrl+Shift+N` → `open_add_category_dialog`（新建分类）。
  - `Ctrl+C` / `Ctrl+X` → `copy_selected_to_clipboard(cut)`：选中的 vault 文件列表写入系统剪贴板 `CF_HDROP`；`drag.rs` 新增 `clipboard_write_files(files, cut)`，同时写 `Preferred DropEffect`（复制 `DROPEFFECT_COPY=1` / 剪切 `DROPEFFECT_MOVE=2`）。`Ctrl+V` → `clipboard_read_files()` 读取 CF_HDROP 与 effect，`cut` 则 `import_external_paths_with(paths, copy_only=false)` 移入，否则 copy_only=true 保留源；如果剪贴板里全是 DeskNestData 内的路径则 toast “这些文件已经在桌匣里了”。`import_external_paths` 拆出 `_with(copy_only)` 供粘贴用，普通 OLE 拖入仍 copy_only=false。
  - 对话框内（`self.dialog.is_some()`）只处理 `Esc` → 关对话框并恢复根焦点，其余键放行给输入框（Ctrl+A、输入字母、Enter 保存不变）。
- 平台层：`drag.rs` 导入 `OpenClipboard/EmptyClipboard/GetClipboardData/SetClipboardData/IsClipboardFormatAvailable/CloseClipboard`、`DragQueryFileW`、`HDROP`、`HANDLE`；`clipboard_read_files/write_files` 从 `desknest-platform-win` re-export；`Services` 新增 `clipboard_write_files` / `clipboard_read_files`，main 接线。
- 实机验证（debug + 真实 profile 的测试副本，窗口 504,18,2868x367，topmost=false/auto_hide=false）：
  - `Ctrl+A` → 截图见 22 个 tile 全部高亮；
  - `F2` → 弹出“编辑显示名称”，预填 `Antigravity`；在输入框 `Ctrl+A`→输入 `AntigravityX`→Enter，data.json 该 item `display_name` 变为 `AntigravityX`；
  - `Delete` → “删除到回收站 / 将 22 个图标移到回收站？”确认框；`Esc` 关闭并恢复焦点（截图未删任何文件）；
  - `Ctrl+C` → PowerShell STA `Clipboard.GetFileDropList()` 读到 `clipboard_files=22`，first = `...\desknest-keys\data\vault\d5c8...\Antigravity.lnk`（系统剪贴板 CF_HDROP 生效）；
  - `Ctrl+X` → `GetData("Preferred DropEffect")` bytes `02 00 00 00`（MOVE）；
  - `Ctrl+V`：用 `Clipboard.SetFileDropList` 放入外部 `PasteProbe.txt` 后 → items 57→58，新 item `PasteProbe.txt` `source_retained=True`、图标 7378 bytes，源文件仍存在（复制语义）；`Clipboard.Clear()` 清掉测试剪贴板；
  - `Ctrl+Shift+N` → “新建分类”对话框（输入框聚焦）；`Esc` 关闭（证明根视图 on_key_down 在子 Input 聚焦时仍能收到 Esc，并把焦点还给根）；`Enter` 在重命名输入框第一次延迟、第二次生效（SendKeys 时序，不是代码问题）。
- 测试数据/脚本均在 `E:\AI_work\.tmp\desknest-keys`（临时 profile 副本，可删）；真实 DeskNestData 没有被改。`fmt` / `clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`（60 项）全过。
- 最终重新打包并启动 release（PID 34020）：exe SHA-256 `6AC36038644A4D9504B9DE0A9B803CA1F5CFB919668FD88168B00CA3A3D87727`；zip 10,693,471 字节，SHA-256 `F547C4E33BD1E7A3A704D4A473B234E631FB6E0AAB61ED14CB531B0DDA6D7FD8`。v0.2.0 Release 附件已替换为这个最新 zip（digest `sha256:f547c4e33bd1e7a3a704d4a473b234e631fb6e0aab61ed14cb531b0dda6d7fd8`），tag v0.2.0 移到快捷键构建提交；旧的下载链接不变、仍为 Latest。

## 2026-12-20 · 不显示任务栏按钮，只保留托盘图标

- 用户要求：打开 DeskNest 时任务栏不要有图标，默认只有托盘图标。
- 实现：`crates/platform-win/src/shell.rs` 新增 `hide_from_taskbar(hwnd)`：把 `GWL_EXSTYLE` 设为 `(style | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW`，并 `SetWindowPos(... SWP_FRAMECHANGED | NOMOVE | NOSIZE | NOZORDER | NOACTIVATE)`；从 `crates/platform-win/src/lib.rs` re-export。`apps/desknest/src/main.rs` 在主窗口创建后（`install_tray` 后）调用；`setup_settings_window` 也对设置弹窗调用，所以主窗口、设置弹窗都不上任务栏 / 不占 Alt+Tab，只剩托盘图标。
- 验证（debug，测试 profile）：主窗口 exstyle `0x200180`（`WS_EX_TOOLWINDOW=true`, `WS_EX_APPWINDOW=false`）；任务栏截图 `E:\AI_work\.tmp\desknest-taskbar\taskbar.png` 中已没有 DeskNest 按钮；托盘 toggle 一次 `vis=False`、再 toggle `vis=True`，exstyle 保持 `0x200180`；齿轮打开设置弹窗，枚举到窗口 exstyle 也 `0x200180`（tool=true/app=false），`WM_CLOSE` 后关闭。
- 验证（真实 release）：PID 12628，窗口 `vis=True rect=504,18,2868x367 ex=0x200180 tool=True app=False`；任务栏截图 `docs/taskbar-tray-only.png` 中仅托盘处有 DeskNest 彩色方块图标（时钟左边、`^` 右侧），任务栏应用区没有 DeskNest 按钮。主窗口标题栏 × / Alt+F4 / 托盘菜单照旧；Alt+Tab 不再出现桌匣（符合“只留托盘”）。
- `fmt` / `clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`（60 项）全过。
- 已重新打包并启动 release（PID 12628）：exe SHA-256 `4323D6C083ADA942F3511962B4A8E2478A6DA127DF1A560A0E32E6A40AE4E1A5`；zip SHA-256 `AF59A322600ADCD20EFF2C74102B24D05715D7461AE594008D83C78EDE797784`（10,683,017 字节）。这是任务栏构建的中间版本；随后快捷键构建完成后，v0.2.0 Release 附件与 tag 已一起更新到最新提交（见快捷键节末）。

## 2026-12-20 · 修复“盒子没了 / 任务栏关闭直接进托盘”（隐藏后关闭确认不可见 + 隐藏几何被保存）

- 用户反馈：托盘有图标但桌面盒子不见；点击任务栏关闭时像是直接进了托盘、没有确认。现场检查：进程 21612 的主窗口 `visible=False`，rect `255,-246,3045x251`，`data.json.window` 为 `x=177 y=-164 w=2015 h=160 auto_hide=false`；备份 `data.json.bak`（11:26:47）同一隐藏几何但 `auto_hide=true`。`y=-164` 是 `hide_target` 对 160 高窗口的自动隐藏目标，且与 `.tmp/data-before-gemini-migration.json`（11:19:52 的好快照 x343 y12 1897x237）相比 x/w/h 也被改过。结论：**自动隐藏/隐藏过程中的隐藏几何被写进了保存状态**，之后关闭窗口或从托盘显示时又按这个屏幕外位置走，用户既看不到盒子也看不到确认框。
- 修复（`crates/ui/src/lib.rs`）：
  - `update_window_state` 在 `!(services.window_shown)()` 时同样跳过持久化（原本只在 folding / auto_hide_hidden 时跳过），避免隐藏/托盘状态下把隐藏几何写盘。
  - 新增 `ensure_dock_on_screen()`：读取物理 `window_rect` 与所在工作区，若可见交集 `<120×30` 物理像素（整窗在屏幕外），把窗口居中到工作区（尺寸 clamp 到工作区，不改尺寸）。`show_dock`（托盘显示 / 单实例唤起）调用它；关闭请求也调用。
  - 关闭请求（`take_close_request` → `Dialog::CloseChoice`）现在先 `if auto_hide_hidden { restore_auto_hide() }`，再 `if !window_shown { show_window() }`，再 `ensure_dock_on_screen()`，最后设 dialog。这样任务栏关闭 / Alt+F4 即使发生在自动隐藏条或托盘里，也会先把窗口恢复到屏幕内再显示“最小化到托盘 / 退出程序”确认框。
- 验证（debug + `.tmp/desknest-recover` 复制的真实 profile）：
  - 用损坏几何（2015×160、y=-164、auto=false）启动 → 自动居中，`vis=True rect=397,924,3045x251`（屏幕内可见）。
  - 托盘显示/隐藏（WM_APP 托盘切换）→ `vis=False`；此时发 `WM_CLOSE` → `vis=True`，截屏确认“关闭桌匣”对话框可见。
  - auto_hide=true 且窗口顶边 y=1 的测试：启动 `504,2,2868x367` → 移开指针后自动隐藏成 `504,-362,...` → 发 `WM_CLOSE` → 窗口恢复 `504,2,...`，截屏确认确认框可见（`docs/close-autohidden-recovery.png`）。
  - `fmt` / `clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`（60 项）全过。
- **真实数据修复**：`DeskNestData/data.json.window` 恢复到出问题前的好几何（x=343 y=12 width=1897 height=237，sidebar_collapsed=true，icon_size=32，sidebar_width=172，glass_opacity=65，topmost=false）；保留用户 11:29 关掉自动隐藏的选择 `auto_hide_enabled=false`。items 仍 57，Gemini 仍 `source_retained=false`、图标 30029 字节。损坏快照留在 `E:\AI_work\.tmp\data-corrupted-window.json`。
- 重新打包并启动 release（PID 15288）；验证可见 `vis=True rect=504,18,2868x367`，MainWindowTitle=桌匣 DeskNest (GPUI)。exe SHA-256 `3280887917B1ABB9DCB4969659B3FD0721399B57D80410EC6179CD12586EBCA1`；zip SHA-256 `C8D27C7D237068CC0605CF418664EA849F24C2ED3274DD25B0DEAA422775491A`。
- 附加验证“盒子里打不开程序”：在真实 release 上点击 Gemini 图标 → 真实 data.json 的 Gemini `launch_count 0→1`，`last_launched=2026-12-20T03:41:40Z`，前台窗口变为 Gemini（hwnd 787980），确认修复后的盒子单击能正常唤起程序。最终运行实例为 release PID 31172（修复代码，数据已恢复）。

## 2026-12-20 · 发布 v0.2.0 公共 Release（免编译下载）

- 仓库 `winbot001/DeskNest` 为 public；main 已推到 `86fc8f0`（docs: link the v0.2.0 portable release），代码修复在 `51eefec`。
- 新建公开 Release **v0.2.0**（tag `v0.2.0` @ `51eefec`，非 draft / prerelease）：https://github.com/winbot001/DeskNest/releases/tag/v0.2.0 ，标题“DeskNest v0.2.0（GPUI / 磨砂玻璃便携版）”。
- 附件 `DeskNest-v0.2.0-win-portable.zip`（10,682,771 字节）已上传，GitHub digest `sha256:9a9bde60830b3446a640bf204fc8de5ada6c798bfbdfa25d95019092db803c16` 与本地 zip 相同；API `releases/latest` 返回 v0.2.0；通过本地代理匿名 HEAD 下载最终 200、Content-Length 10,682,771。旧的 Python 版 v1.0.0 Release 继续保留。
- README 顶部已加“下载最新版（免编译）”链接指向 v0.2.0，并补了一句当前 main @ 51eefec 包含的修复列表。
- 后续在 `7290fe8` 修复后已更新：v0.2.0 Release 附件替换为新构建（10,683,128 字节，SHA-256 `c8d27c7d237068cc0605cf418664ea849f24c2ed3274dd25b0deaa422775491a`，exe SHA-256 `3280887917B1ABB9DCB4969659B3FD0721399B57D80410EC6179CD12586EBCA1`），release notes 更新为 7290fe8 并补上隐藏/恢复修复条目；README 顶部现在写的是 main @ 7290fe8。tag `v0.2.0` 一并移到 `7290fe8`（同一下载链接仍是 Latest 最新构建）。

## 2026-12-20 · 拖入后桌面源文件没跟着过去（跨盘回退成复制）+ Gemini 数据修复

- 用户反馈“桌面的图标没有跟着过去”。检查真实数据：Gemini 项 `source_retained=true`，桌面 `Gemini.lnk` 仍在，dock 里带复制 `C` 标记。
- **根因**：README 与 Python 版（`shutil.move`）都是“拖入真实移动源文件”；Rust `import_one` 在 `copy_only=false` 分支只用 `fs::rename`。桌面在 C:、vault 在 E: 时 rename 跨卷失败，原代码回退为 **只复制并保留源**，并把 `used_copy=true`（于是出现 C）。修复（`crates/core/src/vault.rs`）：rename 失败后先 `copy_path(..., true)` 并确认目标存在，再把源删除（目录 `remove_dir_all` / 文件 `remove_file`）作为真正 move；只有删除失败（权限等）才保留源并把 `used_copy=true` 作为安全的复制回退。`copy_only=true` 的显式复制路径不变。
- **验证**：
  - core example `move_probe`：`C:\Users\...\Temp\desknest-crossvol-test.txt` → `E:\AI_work\.tmp\move-probe-data`：`imported=1 failed=0 retained=false dest_exists=true dest_len=28 source_exists=false`。
  - debug 应用 + C: 的快捷方式副本 `C:\Users\...\Temp\GeminiCross.lnk`（真实 OLE 拖入）：`result=Copy`，新项 `GeminiCross` `source_retained=False`，图标文件 30,050 字节，源文件拖入后不存在。
- **已处理用户数据里的 Gemini**：确认桌面 `Gemini.lnk` 与 vault 内副本 SHA-256 一致；把桌面快捷方式送入回收站（可恢复）；把该 item 的 `source_retained` 改回 `false`；清掉一次失败重试留下的无引用 placeholder `icons\3f230a…-v4.png`。重启 release 后截图 `docs/drop-shortcut-fixed.png` 显示 Gemini 星形图标、无 `C` 角标、桌面快捷方式已不在（仍是 22 个 AI 图标）。
- `fmt` / `clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`（60 项）全过。
- 已重新打包并启动 release（PID 21612）：`desknest.exe` SHA-256 `6C885FC90B3DA65E9C91C04CB50E03E552C5B4B0E4A84C4E83A7D803794D71F8`；zip SHA-256 `9A9BDE60830B3446A640BF204FC8DE5ADA6C798BFBDFA25D95019092DB803C16`。

## 2026-12-20 · 拖入快捷方式后图标空白 + 拖到已有图标上无效

- 用户反馈：把桌面的 `Gemini.lnk` 拖进来后，新图标是空白灰块（带蓝色 `C`）。检查真实数据：`Gemini` 项已经正确导入（kind=shortcut、vault 内 lnk 存在、target 存在、source_retained=true），但 `icons\deced…-v4.png` 只有 915 字节（灰块 placeholder）。`C` 是原有的 `retained_badge`（源文件被保留 / copy），不是坏图标标记。
- **根因 1（空白图标）**：GPUI 的 `on_drop` 是在 OLE `IDropTarget::Drop` 的同一调用栈里同步触发的；`import_external_paths` 当场调用 `extract_icon_png` 时，shell 图标提取在拖放进行中失败 → `ensure_icon` 回退写 placeholder。同样的 `Gemini.lnk` 在单独的 icon_probe 里 `extract_icon_png` 返回 true（256×256、约 30 KB）。修复：所有外部 `on_drop` 只调 `queue_external_drop` 把路径放进 `pending_external_drops`；`on_frame` 下一 tick 再 `std::mem::take` 并调用 `import_external_paths`，这样图标提取在 OLE Drop 返回之后执行。实测修复后拖入快捷方式成功得到 256×256 星形图标（30,029 / 30,050 字节）。
- **根因 2（落在已有图标上无效）**：上一轮只把 `on_drop` 挂到 `dock-region`（以及侧栏），但如果落点正对某个已有图标 tile，tile 自身的 hover hitbox 在网格之上，`dock-region` 的 drop 监听收不到（测试：落点 1000,150 在「千问」图标上 → `result=None`、无新项；落点 1000,300 空白区 → `result=Copy`、成功）。修复：给每个 tile 的 `div#tile-…` 也挂 `on_drop` → `queue_external_drop`；空白区仍由 `dock-region` 兜底。再测同一落点（1000,150）→ `result=Copy`，新项 `GeminiProbe3` 进入当前分类且图标 30,050 字节。
- **修复用户数据里已导入的 Gemini**：用同一 vault 中的 Gemini.lnk 生成的有效 256×256 星形图标覆盖 `DeskNestData\icons\deced7f2f3dd45e597206456c418c089-v4.png`（915 → 30,029 字节）；重启 release 后即可看到正确图标（保留蓝色 C 是复制语义）。
- 测试 profile 截图 `main-fixed.png`：`GeminiProbe`（落在空白区）与 `GeminiProbe3`（落在已有图标上）都显示彩色星形图标；原来的 `Gemini` 当时仍是修复前 placeholder。`fmt` / `clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`（60 项）全过。
- 已重新打包并启动 release（PID 33700）：`desknest.exe` SHA-256 `BFD2DC8C1F18A568F92BB8B6F7939DF8F1ADBD481817B8182CD75F2ACF14CB8D`；zip SHA-256 `35F7D7CC2448F193314963FE00CEC6F1E0528D3A10089F6CC9393371C7A75EAD`。真实数据重启后截图确认 `Gemini` 已显示彩色星形图标（`docs/drop-shortcut-fixed.png`，带复制 C 标记）。

## 2026-12-20 · 修复“图标拖不进去”（外部文件拖入无效）

- **复现**：写了一个真实的 OLE 拖放源（borderless WinForms 窗口 → `DoDragDrop(DataObject(FileDrop), Copy)`，后台线程移动指针到桌匣网格并释放左键），测试 profile 为真实数据的副本。基线（HEAD `b4e293a` 源码编译的 debug，auto_hide 关闭）拖入 `sample.txt` 结果 `result=None`，items 56→56，源文件仍在；修复后同一操作 `result=Copy`，items 56→57，新项 `sample-drop.txt` 进入 `ai` 分类，源文件被移入 vault。
- **根因**：GPUI 的 drop 在 MouseUp 时只触发 `hitbox.is_hovered(window)` 的 `on_drop`；而 `render_grid` 的 `dock-region` 上有 `.block_mouse_except_scroll()`（`BlockMouseExceptScroll`），`hit_test.hover_hitbox_count` 到此截止，祖先 root 的 `on_drop` hitbox 不在 hover 栈里，所以从来不会触发。侧栏分类行与“+ 新建分类”有 `.occlude()`（`BlockMouse`）同样会截断 root 的 drop hitbox。
- **修复**：在 `dock-region`（blocking hitbox 自身）以及侧栏每个分类行、`cat-add` 行都挂 `.on_drop(cx.listener(|this, paths: &ExternalPaths, ...| this.import_external_paths(paths.paths().to_vec(), cx)))`；root 上的原有 `on_drop` 保留，作为标题栏 / 番茄钟面板等未被遮挡区域的兜底。导入到当前分类（与之前行为一致）。`crates/ui/src/lib.rs` 仅 +12 行。
- **自动隐藏下也验证**：测试 profile `auto_hide_enabled=true` 时，先把真实 OLE 拖拽指针移到屏幕顶部已露出条（y≈3），桌匣自动展开；随后移到网格释放 → `result=Copy`，items 57→58，`sample3.txt` 导入 `ai`，源文件消失。说明自动隐藏不会阻止拖入（拖到顶部露出条即可）。
- 验证通过：`fmt` / `clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`（60 项）；release 重新打包并启动（见下）。
- 已重新打包并启动 release（PID 40416）：`desknest.exe` SHA-256 `C46C6A7B100C8BC3145460B5B6036F1D67D2F91A7E120DBB9827033E8B143516`；zip SHA-256 `857318DB37CC41CD7541B57B0E20CB00B9004484E9914195B77AE092AEE6DCB0`。

## 2026-12-20 · 设置改为独立弹窗；玻璃透明度 0–100% 滑杆

- **独立弹窗**：标题栏齿轮不再打开主窗口内的 `Dialog::Settings`，而是 `open_settings_window` → `gpui_kit::open_window` 新建独立窗口（520×620 逻辑像素、屏幕居中、`app_id="desknest.settings"`、标题“设置 — 桌匣 DeskNest”、MicaBackdrop + `setup_secondary_window` 调 `install_frameless_resize` / `set_acrylic_backdrop`，与桌匣同样的深色 Acrylic 外观）。主窗口不再临时加高；旧 `Dialog::Settings`、`settings_scroll`、`settings_expanded_from` 等内嵌 sheet 代码已删除。
- **跨窗口状态桥**：`SettingsBridge { snapshot: SettingsSnapshot, commands: Vec<SettingsCommand>, open, window_handle, close_requested }` 放在 `Rc<RefCell<…>>`。`DeskNestView` 仍是唯一状态所有者：`on_frame` 的 `pump_settings_commands` 应用弹窗发来的命令，`sync_settings_snapshot` 每帧写回快照；`SettingsView`（独立 `Render` 根）每 120ms 轮询快照并刷新，`Drop` 时清 `open` / `window_handle` / `close_requested`。齿轮在弹窗已开时用 `AnyWindowHandle::update` → `window.activate_window()` 置前；`hide_dock`（最小化到托盘）先设 `close_requested=true`，由弹窗自己的轮询调用 `window.remove_window()` 关闭（从主窗口 `handle.update` 里直接移除实测无效）；`auto_hide_tick` 在设置弹窗打开期间暂停。弹窗右上角 × 与底部“完成”都 `window.remove_window()`。
- **设置项**（全部在弹窗）：窗口（始终置顶 / 靠近边缘自动隐藏 / 开机启动）、图标与常用（6/12/18/24 数量、图标大小 −/跟随桌面/＋）、外观（主题、Windows 透明效果状态、打开系统颜色设置、玻璃透明度滑杆）、数据（打开数据目录）。
- **透明度滑杆**：用 gpui-component `Slider` / `SliderState`（min 0、max 100、step 1，初值 `100 - glass_opacity`）。**界面显示的是透明度**：0% = 完全不透明（最深），100% = 全透明（只保留 Acrylic 背景）；拖动实时发 `SettingsCommand::SetGlassOpacity(100 - 透明度)`。持久化仍是 `window.glass_opacity`（0=全透明，100=最深；models 解析 clamp 从 20..100 改为 **0..100**）；UI 的 tint 系数改为成比例：根顶 `.462t`、根底 `.338t`、标题栏 `.677t`、侧栏 `.554t`、面板 `.615t`（t = opacity/100；65 时等同原先的 .30/.22/.44/.36/.40；toast/dialog 透明度固定）。
- 验证（debug + 复制的真实 profile）：点齿轮出现独立窗口“设置 — 桌匣 DeskNest”，802×941 物理（520×620 逻辑 @150%），居中 1519,574；显示“玻璃透明度 35%”（glass_opacity 65）。拖动滑块 35%→70%：data.json `glass_opacity` 65→30，dock 的蓝/粉模糊变明显；拖到最左/最右：`glass_opacity` 100 / 0 均正确并落盘。点“完成”窗口关闭（进程仍在，MainWindowTitle 回到桌匣），再次点齿轮重新打开且滑块保持 70%；点“始终置顶”后 data.json `topmost` false→true，弹窗标签更新为已开启；发 tray toggle 后主窗口隐藏且设置弹窗从窗口枚举中消失（`hide_dock` 联动关闭生效）。`fmt` / `clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`（60 项）全过。
- 已重新打包并启动 release（PID 34372）：`desknest.exe` SHA-256 `47306188507B4801BBE0EAFC92628F91D6A523A33E41B4CC16958374AE5C45C2`；zip SHA-256 `50AE7EB5E01EF3CFBDAFD3F924DEA687890CFA7EB04CE0EA3052059A321C61E2`；真实 profile 保存 h=191 / glass_opacity=65 / topmost=false。

## 2026-12-20 · 设置入口（标题栏齿轮）+ 设置面板 + 可调玻璃不透明度

- **入口**：标题栏右侧、折叠按钮与 × 之间新增齿轮 `IconName::Settings`（`btn-settings`，tooltip“设置”），点击 `open_settings_dialog`。另外“设置 → 个性化 → 颜色 → 透明效果”是 Windows 系统设置，不是本应用的设置。
- **设置面板**：新增 `Dialog::Settings` 自绘模态（标题“设置”，页脚只有“完成”）。窗口高度 < 560 逻辑像素时，打开时 `window.resize(width, 560)` 临时加高（记录 `settings_expanded_from`；`update_window_state` 在此期间跳过，不把临时高度写进 data.json）；对话框通过任何方式关闭后，`on_frame` 恢复原高度。面板 body 为 `settings-body`（`max_h = viewport-140`、`overflow_y_scroll`、`settings_scroll`），内容多也能滚动。`auto_hide_tick` 在任意 dialog 打开时暂停隐藏，避免鼠标移开去读设置时窗口缩走。
- **设置项**：
  - 窗口：始终置顶、靠近边缘自动隐藏、开机启动（按钮显示“已开启/已关闭”，点击即切并立即保存）；
  - 图标与常用：常用显示数量 6 / 12 / 18 / 24 分段按钮；图标大小 − / 跟随桌面 / ＋（复用 `zoom_icon_size`，调整后重置网格并 `persist_flags_now`）；
  - 外观：主题“深色磨砂玻璃（Acrylic）”；读取 Windows“透明效果”注册表值显示 已开启/未开启，按钮打开 `ms-settings:colors`；**玻璃不透明度 65% ±5% 按钮（更透明 −5% / 更不透明 +5%，范围 20–100%）**；
  - 数据：打开数据目录。
- **玻璃不透明度**：`WindowState` 新增 `glass_opacity: i32`（默认 65，解析 clamp 20..100；旧 data.json 缺字段时用默认值；随现有窗口状态一起保存）。UI 用 `t = glass_opacity / 100` 计算 tint：根顶 `0.04+0.40t`、根底 `0.025+0.30t`、标题栏 `0.102+0.52t`、侧栏 `0.074+0.44t`、番茄钟面板 `0.101+0.46t`（t=0.65 时即原先把 0.30/0.22/0.44/0.36/0.40）；toast（0.84）与 dialog（0.90）保持固定以保证可读性。
- 平台层新增 `transparency_effects_enabled()`（读 HKCU Themes\Personalize\EnableTransparency）与 `open_transparency_settings()`（`cmd /C start ms-settings:colors`），经 Services 注入 UI；Cargo 无新依赖。
- 验证（实测 profile，debug）：在 1897×191 的矮窗口点齿轮 → 窗口临时变为 560 逻辑高，设置页全部区块可见（`docs/settings-page.png`）；点“更透明 −5%” → 测试 data.json `window.glass_opacity` 65→60，玻璃更透（`settings-opacity-60b.png`）；点“完成” → 对话框关闭、窗口回到 298 物理高，data.json `window.height` 仍为 191（临时高度未写入）。`fmt` / `clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace` 60 项全过。
- 已重新打包并启动 release（PID 40832）：`desknest.exe` SHA-256 `C1D6F68DCE7998380651AC8D7AB99834B809A915B446CA85AAC32FDE77AE0929`；zip SHA-256 `797194B1BAA3BF67742BCFCB193F289EE237640D7F1116404994697113511C9D`。

## 2026-12-20 · 磨砂玻璃真正生效：打开 Windows「透明效果」

- 用户说“那就做磨砂玻璃”。复查发现 `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\EnableTransparency = 0`：Windows 关闭「透明效果」时，DWM 的 Mica/Acrylic 会退化成纯色（之前截图里是均匀灰，并非接线没生效）。
- 已把 `EnableTransparency` 设为 `1`，广播 `WM_SETTINGCHANGE / ImmersiveColorSet`，并重启 DeskNest（release PID 12324）；窗口立刻透出桌面壁纸的蓝 / 粉模糊渐变，`docs/theme-glass-acrylic.png` 已更新为真实生效后的截图。用单实例唤起把窗口显示出来供查看。
- README 已补充：Acrylic 模糊需要 Windows 11 22H2 及以上，**且「设置 → 个性化 → 颜色 → 透明效果」要开启**；关闭透明效果或旧系统上只剩半透明 / 灰层，没有模糊。这台机器已开启并确认。
- 代码无须变更（`7a887d9` 的 DWM Acrylic 接线与 `6bce506` 的关闭确认保持）；release 已是 6bce506 的打包产物。

## 2026-12-20 · 修复“没有托盘” + 关闭前询问（最小化到托盘 / 退出程序）

- **托盘排查**：托盘图标其实已由 `Shell_NotifyIconW` 成功创建，只是 Windows 11 默认把新图标折叠进了任务栏 `^` 隐藏图标区（截图是溢出面板第一格：深蓝底 + 蓝/绿/橙三色块，正是 DeskNest）。`HKCU\Control Panel\NotifyIconSettings\<hash>` 中 dist exe 对应项的 `IsPromoted` 为空 → 被折叠。已把该值设为 `1`；重启后图标直接显示在时钟左侧（证据 `docs/tray-promoted.png`）。以后路径变化仍需在“设置 → 个性化 → 任务栏 → 其他系统托盘图标”里打开。
- **关闭确认**：`main` 里给窗口注册 `window.on_window_should_close(cx, |...| { flag.set(true); false })`，用 `Rc<Cell<bool>>` 接住任务栏关闭 / Alt+F4 的 WM_CLOSE（返回 false 拦截），view 的 on_frame 用 `take_close_request` 消费：若窗口被最小化/隐藏先还原，然后 `Dialog::CloseChoice`。
- **对话框**：`Dialog::CloseChoice` 自绘模态：“关闭桌匣 / 要最小化到托盘，还是退出桌匣？”；按钮为 取消 / 最小化到托盘（`hide_dock`）/ 退出程序（`quit_app`）。通用对话框页脚改为仅 `ok_label` 非空时显示，CloseChoice 自带三按钮页脚。
- **标题栏关闭按钮**：右上角新增 `IconName::X` 的 `btn-close`（tooltip 关闭桌匣），点击同样打开 CloseChoice；`cancel` 仅关闭对话框。
- 验证（临时 data dir，debug）：发 `WM_CLOSE` → 出关闭确认模态（`docs/close-choice-dialog.png`）；点“最小化到托盘” → `IsWindowVisible=False` 且进程存活；发托盘回调 → 窗口恢复 visible；再次 `WM_CLOSE` → 点“退出程序” → 进程退出。`fmt` / `clippy --all-targets -- -D warnings` / `cargo test --workspace` 60 项全过。
- 已重新打包并启动 release（PID 35332）：`dist\DeskNest\DeskNest.exe` SHA-256 `34E79BFA…3411DB`；zip SHA-256 `B0B5A553…BEC6FA`；`IsPromoted=1` 保持，10:37 截图确认托盘图标在任务栏时钟左侧（`docs/tray-promoted.png`）。

## 2026-12-20 · 磨砂玻璃（Acrylic）主题

- 目标：把当前不透明深色界面改成半透明磨砂玻璃。新增 `GLASS_*` 透明度常量：根渐变叠层 0.30→0.22，标题栏 0.44，侧栏 0.36，番茄钟面板 0.40，toast 0.84，对话框 0.90；白描边 / accent 保持。
- 关键坑：只改 view 的 `.bg` 无效。`gpui_component::init` 注册的 `WindowStateHost` RootPlugin 会给整窗 surface 刷 `cx.theme().tokens.background`（不透明）。在 `DeskNestView::new` 的 `Theme::update` 里把 `theme.tokens.background` 与 `theme.colors.background` 都设为 transparent 后，层级半透明才真正生效。
- 窗口背景：`WindowOptions.window_background = WindowBackgroundAppearance::MicaBackdrop`（非 Opaque 才会让 renderer 用 alpha=0 清屏）。窗口创建后调 `platform::set_acrylic_backdrop(hwnd)`：`DwmSetWindowAttribute` 设 `DWMWA_USE_IMMERSIVE_DARK_MODE=1` + `DWMWA_SYSTEMBACKDROP_TYPE=3`（`DWMSBT_TRANSIENTWINDOW`，即 Win11 Acrylic）。
- 选型实测（本机 Win11 build 26300，测试 profile + 亮色渐变背景，截图对比）：
  - 旧 `WindowBackgroundAppearance::Blurred`（SetWindowCompositionAttribute accent state 4）→ 近黑色，几乎看不到背景；
  - `Transparent` → 亮色完全透出、无模糊（验证了 alpha 链已通，也可作无 Acrylic 时的退化外观）；
  - `MicaBackdrop` → 跟随系统浅色，亮灰且白字对比差；
  - 自定义 `DWMSBT_TRANSIENTWINDOW` + dark → 深灰磨砂玻璃，文字对比够；作为最终方案。
- 平台层：workspace `windows` features 新增 `Win32_Graphics_Dwm`；`crates/platform-win/src/shell.rs` 新增 `set_acrylic_backdrop(hwnd)` 并 re-export；`apps/desknest/src/main.rs` 初始化窗口时调用。
- 验证：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 60 项全过。实机截图：`docs/theme-glass-acrylic.png`。
- 已重新打包并启动 release（PID 1884）：`dist\DeskNest\DeskNest.exe` 30,344,192 bytes，SHA-256 `9A3DF580…131D1F`；`dist\DeskNest-v0.2.0-win-portable.zip` 10,554,970 bytes，SHA-256 `014127A1…B4158E`；HKCU Run\DeskNest 已恢复指向 dist exe。
- 边界：DWM system backdrop 只有 Windows 11 22H2+ 支持；旧系统上属性调用无效，外观为半透明暗色叠层但无模糊。未加主题切换开关，磨砂玻璃直接作为当前默认。

## 2026-12-20 · GPUI 功能补齐第三批：托盘 / 自动隐藏 / 文件拖放 / 右键菜单 / 多选 / 单实例

在 `4f2ce9e` 的 vault + Win32 底层上，本轮把这些能力真正接到 `crates/ui/src/lib.rs` 与 `apps/desknest/src/main.rs`（新增 `crates/ui/src/autohide.rs`、`selection.rs`、`menu.rs`）。

### 新增 / 接线

- **单实例**：`main` 最先 `acquire_single_instance()`；拿不到就 `notify_existing_instance()` 后退出（mutex guard `mem::forget` 存活至进程退出）。新窗口收到广播消息 → `take_show_request()` → `show_dock`（恢复自动隐藏、show/raise/activate）。
- **托盘**：`install_tray(hwnd)`；`on_frame` 每 tick 取 `take_tray_commands()` 交给 `handle_tray_command`：显示/隐藏切换、置顶、开机启动、自动隐藏、常用数量（写 `favorites_limit` 并重建常用页）、打开数据目录、退出（落盘 → `remove_tray` → `window.remove_window` → `cx.quit`）。`sync_tray` 只在状态变化时 `update_tray_state`（visible 用 `is_window_shown` 实测）。
- **边缘自动隐藏**：工作区边缘 12px 内触发；窗口移到隐藏目标，仅留 5px 触发条；鼠标键按下或光标在窗口内时不隐藏；原非置顶会在隐藏期临时置顶，恢复后还原。光标到对应边 5px 区域且位于恢复矩形跨度 ±6px 内时恢复。开关读写 `WindowState.auto_hide_enabled`；隐藏/换位期间不落盘错误几何。阈值/目标/显隐判定是纯函数（4 个单测）。
- **拖入**：根视图 `.on_drop::<ExternalPaths>` → `import_external_paths`：`Vault::import_paths(..., copy_only=false)` 到当前分类（“常用”则导入后固定）；每项调 `ensure_icon`（`extract_icon_png`，失败回退 placeholder），写 `icons/<id>-v4.png` 缓存与 `icon_cache_path`，刷新；toast 提示移入/复制/失败。
- **拖出**：tile 左键按下记录候选，grid 鼠标移动累计 ≥10 逻辑 px → `start_drag_out`：按当前网格顺序收集选中项的有效仓库路径，后台线程 `drag_files_out(paths, false)`（OLE `CF_HDROP`）。Copy → toast 提示保留；Move → `finalize_external_move` + 重建；Canceled 忽略。`drag_in_progress` 防重入。
- **多选**：`selected: HashSet` + `selection.rs`。左键按下：Ctrl 切换、Shift 以 anchor 选中当前顺序闭区间（无 anchor 或 anchor 不可见时单选）、普通点击单选；Ctrl 优先于 Shift。选中 tile 用 accent 42/255 高亮。切分类清空，rebuild 时按现有 item 剪枝。6 个单测。
- **右键菜单**（`menu.rs` 的 `MenuCommand` 手写 `Action`；native 菜单来自 `gpui_kit::component::native_menu::NativeMenu`）：
  - 图标：打开、编辑显示名称、在仓库中显示、固定到常用 / 从常用移除（多选批量）、移动到分类子菜单（已在该类 / 已固定则禁用）、移出到桌面、删除到回收站（确认框）。
  - 分类（虚拟“常用”只有禁用的“按使用频率自动排序”）：重命名、更改颜色、自动排列（名称 / 类型 / 添加时间）、向左 / 右移动、删除分类（选择承接分类）。
  - 空白区：自动排列（当前分类）、图标大小跟随桌面（`icon_size=0` 并持久化）。
  - 关键接线：菜单显示前 `window.focus(&focus_handle)`，根视图 `.track_focus(&focus_handle)`，根 `.on_action::<MenuCommand>` → `on_menu_command`。否则无焦点时 `dispatch_action` 从合成根节点开始，走不到普通元素上的 `on_action`。
- **对话框**：`Dialog` 枚举 + 自绘模态 overlay：改图标名、改分类名（gpui-component `InputState` + 订阅 Enter）、新建分类（名称 + 6 色板 → `add_category`）、改分类颜色、删除分类（选承接分类）、删除到回收站确认。侧栏“新建分类”由占位 toast 改成真正打开对话框。
- **持久化 / 启动**：`toggle_topmost`、自动隐藏开关、图标大小恢复用 `persist_flags_now` 立即落盘；启动时把 `store.state.window` 对齐 `runtime_window()`（旧的 `from_raw` 最小高度会把紧凑窗口写坏）；`autostart=true` 时刷新 HKCU Run 指向当前 exe。

### 验证

- `cargo fmt --all -- --check` 通过。
- `cargo clippy --workspace --all-targets -- -D warnings` 通过。
- `cargo test --workspace` 通过 **60**：app 3、core 38、platform-win 9、**ui 10**（新增 4 个 autohide + 6 个 selection）。
- 实机 smoke（临时 data dir，debug 构建）：
  - 单实例：隐藏窗口后启动第二个实例，第二个 51ms 退出（code 0），已有窗口恢复 visible，仍只有一个 DeskNest 进程。
  - 托盘回调：向 dock 发 `WM_APP+1 / WM_LBUTTONUP` 第一次 `IsWindowVisible=False`，第二次 `True`。
  - 自动隐藏：`auto_hide_enabled=true`、窗口 top=6 → 光标离开后 rect 移到 y=-606（只留 5px 条，IsWindowVisible 仍 true）；光标到顶部触发带后 rect 恢复。
  - 图标右键：弹出原生菜单（打开 / 编辑显示名称… / 在仓库中显示 / 固定到常用 / 移动到分类 / 移出到桌面（1）/ 删除到回收站（1））；键盘选中后 `Pin` 命令执行，测试 data.json 的 WorkBots `pinned=true`。
- 新建分类：模态渲染（输入框聚焦 + 6 个色块 + 取消/创建）；输入并点“创建”后 data.json categories 6→7（合成输入法导致测试名字乱码，属测试输入问题）。
- 已用 `tools/build_portable.ps1` 重新打包：`dist\DeskNest\DeskNest.exe` 30,348,800 bytes，SHA-256 `E53482AC…6344D`；`dist\DeskNest-v0.2.0-win-portable.zip` 10,554,813 bytes，SHA-256 `B5A723EE…8C8F`。已启动 release 实例（PID 21796），并把测试期间临时指向 debug exe 的 HKCU Run\DeskNest 恢复为 `dist\DeskNest\DeskNest.exe`。
- 未自动化验证真实 OS 拖入/拖出（OLE 交互需要真实鼠标）：已编译、纯逻辑有单测，拖放路径接到 GPUI `on_drop` / `drag_files_out`。
- 仍未移植：网格内拖放排序、拖到侧栏分类、侧栏长按拖动排序、权限助手 / 管理员重启。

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
