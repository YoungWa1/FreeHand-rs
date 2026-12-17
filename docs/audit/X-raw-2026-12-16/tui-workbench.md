# 审计报告：tui/workbench

## 结论（3-5 句）
本次对 `crates/freehand-tui/src`（约 10k 行）与 `crates/freehand-workbench/src`（约 15k 行）做了逐文件通读式只读审计（受 8 分钟时限约束，`mcp.rs`、`export.rs` 仅做了定向抽查，见“未能覆盖”）。
总体工程质量较高：路径校验统一走 `SafePath`/`freehand_core::paths`，原子写有统一 `fsutil::write_atomic_unique`，`git` 子进程普遍设超时、清 `GIT_*` 环境并 `hide_console`，文档/上游对照注释非常细致。
主要问题集中在三类：(1) 子进程输出/输入的**无界缓冲与管道读取时序**（存在实际死锁与内存放大）；(2) 少量状态/持久化写入点**不是原子或不是串行**（snapshots 索引、catalog 合并读改写、history 追加）；(3) TUI 层**宽度度量与选区状态有多份实现且语义不一致**（CJK/emoji 下错位、陈旧选区）。
另有 1 处导出 HTML 链接白名单漏洞（协议相对 URL 可绕过 scheme 检查）与 Windows 下的若干降级/回退缺陷。

## 发现（按严重度排序）

### F1 [高] `tui/src/files.rs`：`git ls-files` 不读 stdout 就等进程退出，大仓库必然 5 秒超时
- 位置：crates/freehand-tui/src/files.rs:128-176（关键处 :153-168 等待循环，:169 才 `stdout.take()`）
- 现状：`git_files` 用 `Stdio::piped()` 启动 `git ls-files -z -co --exclude-standard`，随后在循环里 `try_wait()` 等它结束，直到 `started.elapsed() > 5s` 才杀进程；stdout 管道在 :169 进程退出后才读取。
- 问题/后果：管道缓冲区（Windows/Linux 64KB 量级）写满后 git 会阻塞在写 stdout，永远不会退出；20k 条路径约数百 KB，因此**只要仓库有几百到几千个文件，`git_files` 每次都会死锁 5 秒再超时返回 `None`**，然后退化为整树 `read_dir` 遍历（又慢又受 `MAX_FILES` 截断）。`FileIndex::list` 每 15 秒过期重扫，等于每 15 秒卡 5 秒，`@` 补全在大仓库上基本失效（一旦超时，结果集经常为空或不全）。同类写法在 `clipboard.rs:439-506`（用了 `thread::scope` 边读边等）和 `workbench/mod.rs:867-902`（先用线程读）都是对的，只有这里漏了。
- 建议：把 `stdout.take()` 提前到等待循环之前，在独立线程（或 `scope`）里 `read_to_end` 并与 `try_wait` 并行；超时分支必须先 kill、wait 再 join 读取线程。补一条测试：造 > 2000 个文件的临时目录（或 fake `git` 输出 > 1MB）断言 1 秒内返回全部文件名、且不走 walk 回退。

### F2 [高] `snapshots.rs`：检查点索引非原子写 + 解析失败静默返回空列表，可能静默丢失全部 `/undo` 历史
- 位置：crates/freehand-workbench/src/snapshots.rs:199-205（`save` 用 `fs::write` 直接覆盖）、:150-159（`entries()` 解析失败 `Err(_) => Ok(Vec::new())`）
- 现状：`Store::save` 直接 `fs::write(&self.index, render_entries(entries))`，没有临时文件 + rename，也没有 fsync；`Store::entries` 对 JSON 解析错误一律当作“空列表”。
- 问题/后果：`checkpoint()` 在 `entries()` + `push` + `save()` 之间没有跨进程锁保护（`guard()` 锁的是共享 snapshot 仓库目录的 `freehand.lock`，锁对象是仓库而不是本会话的 `snapshots.json`，虽然目前同仓库共用锁，但 CLI 与服务端若指向不同 home/仓库路径就无互斥）。一旦上一次写入被中断（崩溃/断电/磁盘满），文件残留半截 JSON：`entries()` 返回空，`checkpoint()` 随后用“只有新条目”的列表覆盖整个索引，**之前所有 checkpoints 永久丢失且没有任何报错**；`undo()` 则表现成“没有可撤销的内容”。这与 `catalog.rs:466-475` 自己声明的“所有原子写统一走 `fsutil::write_atomic_unique`”的约定不一致。
- 建议：`save` 改用 `freehand_core::fsutil::write_atomic_unique`；`entries()` 在解析失败时返回 `Err(ExtrasError::Io/Refused)`（或至少把损坏文件改名备份并在 `disabled` 中给出原因），不要静默当空；给 `snapshots.json` 的读改写加与 `config.lock` 同级的锁。补测试：写入半截 JSON 后 `checkpoint` 不得覆盖原文件、`undo` 报出可理解的错误。

### F3 [高] 子进程 stdout/stderr 无界缓冲：`workbench::run` 与 `snapshots::run_raw`
- 位置：crates/freehand-workbench/src/workbench/mod.rs:867-902（:871-882 线程 `read_to_end` 进 `Vec`，:902 之后才 `head_chars(&stdout, RUN_STDOUT_LIMIT)`）；crates/freehand-workbench/src/snapshots.rs:1433-1475（:1443-1451 同样无界）
- 现状：限制常量 `RUN_STDOUT_LIMIT = 1_000_000` 与 `RUN_STDERR_TAIL = 4000` 只在**进程退出后**对整段字符串截断，读取阶段把全部输出无上限地读进内存。`limits.rs` 的 npm 安装、`clipboard.rs` 的 `read_all` 同理。
- 问题/后果：Git 子命令被异常输入触发大输出（如 `git show` 大文件、`git diff` 无 `--stat`、用户配置的 `core.pager`/外部 diff、脚本化 `!` 命令或 npm 安装刷屏）时，服务端/桌面壳内存会随输出线性增长直至 OOM；超时只在 20s/120s/30s 后生效，期间无上限。对“新文件 1MiB 上限”这种前例子，这里没有任何上限。
- 建议：改为有界读取：读到 N 字节后继续 drain 但丢弃（保留尾部 `RUN_STDERR_TAIL` 用环形缓冲），或在超限时 kill 子进程并返回截断结果；`read_to_end` 换成 `Read::take(limit + 1)` 循环。补测试：一个输出 100MB 的 fake 子进程断言内存有界且返回带 `cut` 标记的结果。

### F4 [中] `export.rs`：`safe_url` 把协议相对 URL（`//host/path`）当相对引用放行，导出页可被引到 UNC/SMB
- 位置：crates/freehand-workbench/src/export.rs:2033-2052（关键：:2049 `let head = lower.split(['/', '?', '#']).next()`）
- 现状：白名单是 `http/https/mailto/file`，其余按“第一个 `/` `?` `#` 之前不含 `:` 即相对引用”放行。对 `//attacker.example/share`，`head` 是空串（不含 `:`），于是被接受并原样写入 `<a href="//attacker.example/share">`（见 :2058-2070）。
- 问题/后果：导出的 HTML 从 `file://` 打开时，协议相对 URL 会解析为 `file://attacker.example/share`，在 Windows 上等价于访问 `\attacker.example\share`，点击即可触发出站 SMB 连接（NTLM 哈希泄露/内网探测），绕过了该函数“只允许安全 scheme 和本地相对引用”的设计目标。
- 建议：相对引用判定改为拒绝以 `//`、`\` 开头的路径（以及 Windows 盘符形式 `c:`）；`file:` 也建议收窄（至少 `file://host/` 拒绝）。补测试覆盖 `//evil`、`\\evil\share`、`jaVasCript:`、` data:text/html`（前导空格）。

### F5 [中] `post.rs`：`copy_tree` 在无法创建符号链接时回退为“跟随链接递归”，链接环会导致无限递归
- 位置：crates/freehand-workbench/src/workbench/post.rs:1070-1099（:1082-1092：`link_path` 失败时 `if from.is_dir() { copy_tree(&from, &to, ignore_git)?; }`）
- 现状：`copy_tree` 对 `kind.is_symlink()` 先尝试 `link_path`（Windows 非管理员/未开开发者模式时几乎必然失败），失败后对目录型符号链接**跟随目标递归复制**。
- 问题/后果：项目里存在 `a -> ..`、`b -> a/b` 之类循环符号链接时（`save-as` / `promote` / 跨卷 `move_path` 都会走 `copy_tree`），回退路径无限递归直至栈溢出或写爆磁盘；`scan` 的 `FileIndex` walk（见 F5b）也有同类问题。另外跟随符号链接会把仓库外的内容静默拷入新目录。
- 建议：链接创建失败时改为**跳过并在结果中报告**，或读取 `read_link` 目标后按链接目标深度做环路检测；至少加 `visited` 规范路径集合与深度上限。补一条测试：在临时目录造自引用链接，`copy_tree` 必须在有限步内返回。相关：crates/freehand-tui/src/files.rs:85-120（非 git walk 用 `entry.metadata()` 跟随链接且无访问集合，符号链接目录环会无限压栈）。

### F6 [中] `selection.rs` 与 `log.rs` 有两套不同的字符宽度实现，选区复制在 CJK/emoji/组合字符下错位
- 位置：crates/freehand-tui/src/selection.rs:124-156（手写范围表 `cell_width`），对比 crates/freehand-tui/src/log.rs:429-431（`unicode_width::UnicodeWidthChar`，渲染与折行实际用的就是它）；使用处 selection.rs:67-96、:104-110
- 现状：渲染/折行/`cells()` 用 `unicode-width`，鼠标选区反解文本时用一份手写码段表（缺 variation selector、ZWJ emoji、部分 Unicode 15 宽字符、更多组合区间），且 `measure()` 又复制了一份 `strip_ansi`（log 侧已有 `clean_line`）。
- 问题/后果：行内出现 emoji（`👨‍👩‍👧`、旗帜、带 VS16 的字符）或较新 Unicode 宽字符时，选区列号与渲染列号不一致，复制出的文本会**整体偏移/截断到相邻字符**；两套实现长期也会继续漂移，属于重复代码 + 正确性缺陷。
- 建议：删除 `selection::cell_width`/`strip_ansi`，统一调用 `log::cell_width`/`log::clean_line`；补表驱动测试用真实渲染出的 frame 反查选区，覆盖 emoji ZWJ、VS16、CJK、组合重音。

### F7 [中] `tui/commands.rs` 的 `fit` 按字符数截断而不是显示宽度；与 `layout::fit` 语义不同
- 位置：crates/freehand-tui/src/commands.rs:2023-2033（`text.chars().count() <= width`），对比 crates/freehand-tui/src/layout.rs:667-681（按 `UnicodeWidthChar` 计算）
- 现状：两份 `fit` 同名不同义：`commands.rs` 用 `chars().count()` 当宽度。
- 问题/后果：含中文/emoji 的 `/status`、`/help`、错误提示等文本会被判定为“未超宽”而不截断，实际显示宽度可翻倍，撑破 footer/日志布局出现折行错位；反之若只按字符数取前 N 个，宽字符会溢出。这是可复现的显示缺陷。
- 建议：`commands.rs::fit` 直接 `use crate::layout::fit`（或搬到公共 util）；补测试：`fit("中文中文", 5)` 结果宽度 ≤5 且以 `…` 结尾。

### F8 [中] `tui/history.rs`：共享历史文件追加写无锁且多次 write，并发交错 + 无界增长
- 位置：crates/freehand-tui/src/history.rs:59-77（:67 打开 append，:71-75 先写注释行再逐行 `writeln!`）
- 现状：每次 `store` 用多次 `write!`/`writeln!` 向跨会话共享的 `history` 文件追加，没有文件锁；文件没有大小/条数上限。
- 问题/后果：CLI 与桌面壳/服务端（文档明确说“两个运行时共读”）同时记录时，两次 append 的多次 write 可能交错，产生缺少 `# folder` 头或 `+` 行错位的条目，`load` 会把整段错归到前一条的 folder；`folder_of` 依赖 ` · ` 分隔，交错的注释行还会污染历史。长期使用文件无限增长，每次 `load` 全量读入内存。
- 建议：整条记录先拼成一个 `String` 再单次 `write_all`（可显著降低交错窗口），并使用 `freehand_core::lock` 加锁；加入条数/字节上限（保留最近 N 条）并写测试模拟两条并发 `store`。`load` 里 `where_ == here` 在 Windows 上大小写/分隔符不同会被归为 others，建议用 `paths::compare_key`。

### F9 [中] `post.rs`：`move_path` 跨卷回退（copy + remove）非事务，失败会留下目标副本并让重试被“目标已存在”拒绝
- 位置：crates/freehand-workbench/src/workbench/post.rs:384-393（`rename` 失败 -> `copy_tree` 然后 `remove_dir_all`），调用点 :314-319（`restore`）、:1040-1050（`save_as` promote+move）
- 现状：`std::fs::rename` 失败（跨卷在 Windows 上很常见）后做 `copy_tree(source,target)` 再 `remove_dir_all(source)`；两步之间任一步失败都直接返回错误。
- 问题/后果：`copy_tree` 完成而 `remove_dir_all` 失败（文件被占用/权限）时，返回 500 但目标已在；用户重试 `restore` 会命中 :312-316 的 “A session already has this name”，`save_as` 会命中 “destination already exists”，形成**不可恢复的半成品状态**；而 `promote+move` 分支之后还会 `create_dir_all(cwd)`（:1049）把源目录重建为空，即便前面 remove 失败也照样建。
- 建议：失败时回滚已复制的目标（`remove_dir_all(target)` 并报告原错误），或先 write 一个标记/直接返回 `Conflict` 并提示“已复制，请手动清理”；`save_as` 的 promote 成功路径应先确认 `remove_dir_all` 成功再重建 `cwd`。补测试：模拟跨卷（禁用 rename）并在复制后注入删除失败。

### F10 [中] `catalog.rs`：`write_cache` 读改写合并无跨进程锁，并发 sync 丢更新
- 位置：crates/freehand-workbench/src/catalog.rs:435-452（注释自认 `_settings_lock` 不可用，:439-444 先 `read_cache` 再合并再原子写）
- 现状：原子写保证了文件不会半截，但“读旧值→合并→写回”没有串行化；进程内只有 `blob` 级别的 `sync_lock`（:640-659，且只覆盖 `ensure_slugs`，不覆盖 `sync_from` 的直接调用者如 CLI `models --sync` 与服务端收尾）。
- 问题/后果：CLI 与服务端同时同步（或一次手动 `models --sync` 与页面首开）时，后写者覆盖前写者刚合并的 models/efforts，部分模型的 pricing/context_window 丢失；还要注意 `ensure_slugs` 在持全局 `sync_lock` 时做 15s 网络请求（:659-673），会把**所有 home** 的其它请求一起阻塞 15 秒。
- 建议：`write_cache` 用 `freehand_core::lock::acquire_ordered`（与 `config.lock` 同思路）包住读改写；`sync_lock` 改为按 home 分桶或至少在锁内再次读缓存并合并。补测试：两个线程并发 `sync_from_timeout` 不同目录（或注入延迟），
断言最终文件同时包含两批模型。

### F11 [中] `tui/app.rs`：`input_anchor` 在普通光标移动/历史回溯/提交后未清理，产生陈旧选区
- 位置：crates/freehand-tui/src/app.rs:1668-1699（`history_prev/history_next` 只改 `input`,`cursor`）、:934-941（`submit` 清 `input`,`cursor` 未清 anchor）、:661-729（`WordLeft/WordRight/MoveHome/MoveEnd/DeleteWord` 未清 `input_anchor`，而 `MoveLeft/MoveRight` 在 :604/:711 清了）
- 现状：Shift 选择会设置 `input_anchor`；之后按 Up（历史）、Home/End/Ctrl+←/Ctrl+W 或回车提交时，anchor 仍指向旧文本中的字符下标；`has_selection`（:359）与渲染（:1484）只看 `anchor != cursor`。
- 问题/后果：提交后输入框为空但 `has_selection` 仍为真（Ctrl-C 会走 `CopySelection` 而非取消/清空），若接着输入使长度超过旧 anchor，屏幕上会莫名出现一段“被选中”的高亮文本；`selected_input()`（:1572-1596）只把 `end` 夹到 `chars.len()`，当 anchor > 新长度且 `start = min(anchor,cursor)` 大于 `end.min(chars.len())` 时 `chars[start..end.min(len)]` 会触发 **slice 越界 panic**（典型路径：选中到第 20 字符 → 输入历史回溯到 5 字符（cursor=5）→ 按 Home 使 cursor=0 → 此时 `start=0` 安全，但若之后再 Shift 选择/或 `TakeBack` 等外部替换 input 的路径未重置 anchor，就可能落到 `start > end` 的分支）。
- 建议：给 `App` 增加 `clear_selection()` 并在所有非选择类动作（History*/Move*/Word*/DeleteWord/submit/vi 切换）与外部 `set_input` 路径统一调用；`selected_input`/`token_range` 开头 `start = start.min(chars.len()); end = end.min(chars.len()).max(start)` 做防御性夹取。补测试：选中后按 Up、提交、Ctrl-W 各一次，断言 `has_selection()==false` 且不 panic。

### F12 [中] `terminal_input.rs`：bracketed paste 缓冲无上限；畸形 CSI 会丢弃缓冲区中其后的正常输入
- 位置：crates/freehand-tui/src/terminal_input.rs:79-97（paste 模式只在找到 `ESC[201~` 时 drain）、:76 `feed` 直接 `extend_from_slice`；:202-207（`if index > 64 { return Step::Done(self.buffer.len(), None); }`）
- 现状：`CSI 200 ~` 之后到 `CSI 201 ~` 之前的字节全部累积在 `self.buffer`，没有长度上限；`parse_csi` 遇到超过 64 字节仍无终结符的序列时返回 `Done(buffer.len(), None)`，把整个缓冲区（包括其后已到达的按键/粘贴内容）一次性丢弃。
- 问题/后果：(1) 终端故障或误发 `ESC[200~` 时内存无界增长，且期间所有正常按键都进不了界面；(2) 超长 CSI（某些终端 resize/像素报告、鼠标 burst）会连坐丢掉随后的用户输入。
- 建议：paste 缓冲设上限（例如 10MiB，超出则截断并合成 Paste 或丢弃并提示）；`:206` 的丢弃范围改为只丢当前 CSI（消费到 `end` 或 64 字节），不要 `buffer.len()`。补测试：注入未闭合 `ESC[200~` + 1MB 数据，断言缓冲有界且后续按键仍可解析。

### F13 [低] `clipboard.rs`：Unix 下 `which` 只看 `is_file()` 不看可执行位，导致后续 helper 被跳过
- 位置：crates/freehand-tui/src/clipboard.rs:435-437（`:436 directory.join(program).is_file()`），配合 :130-134 的 `break`
- 现状：`executable()` 在非 Windows 只判文件存在；若 PATH 里有一个不可执行的 `pbcopy`（或目录占位），`env.which` 为真，spawn 失败后按上游语义 `break` 跳出链，`wl-copy/xclip/clip` 全部不试，直接退到 OSC 52；Windows 分支（:422-433）也是 `is_file`，未检查 `PATHEXT` 的可执行性。
- 问题/后果：本可用的剪贴板助手不被使用，退化为 OSC 52（部分终端不支持/限制 100KB），粘贴失败且无提示。
- 建议：Unix 加 `mode & 0o111 != 0`（与 `limits::is_executable` 一致）；补一条不可执行文件的测试。

### F14 [低] `snapshots.rs`：`merge_text` 在共享临时目录用可预测目录名
- 位置：crates/freehand-workbench/src/snapshots.rs:641-660（`std::env::temp_dir().join(format!("freehand-merge-{}-{}", pid, counter))`，`let _ = fs::remove_dir_all(&dir)` 后 `create_dir_all`）
- 现状：目录名仅由 pid + 原子计数组成，位于全局可写临时目录；写 `current/turn-end/turn-start` 三个固定文件名。
- 问题/后果：多用户 Unix 上本地攻击者可预建目录或植入符号链接：`remove_dir_all` 因权限失败被忽略，`create_dir_all` 对已存在目录成功，随后 `fs::write` 跟随符号链接覆盖任意可写文件；同理可读取合并结果。
- 建议：改用 `fsutil::write_atomic_unique` 风格的不可预测临时目录（`create_dir` 独占 + 随机后缀）或 `tempfile` 类实现；创建后校验不是符号链接。补测试：预置同名目录应导致 `create_dir` 失败而非复用。

### F15 [低] `get.rs` 的 `skills`：单个非 UTF-8 / 不可读 `SKILL.md` 让整个列表 500
- 位置：crates/freehand-workbench/src/workbench/get.rs:923（`std::fs::read_to_string(&path).map_err(...unexpected...)`）
- 现状：`for path in found` 循环里对每个文件 `read_to_string`，任一失败直接 `?` 返回 500。
- 问题/后果：用户手工在 `~/.freehand/skills` 放一个二进制/GBK 编码的 `SKILL.md`，整个 Skills 页面就再也打不开（其它技能全部不可见）。
- 建议：改为 `match` 跳过并（可选）在返回里带 warning 列表，与 `files` 的“best effort”一致。

### F16 [低] `get.rs` 的 `files`：`cut` 判定为 `rows.len() == FILES_LIMIT`，可能误报
- 位置：crates/freehand-workbench/src/workbench/get.rs:956-993（:962 循环前 `if rows.len() >= FILES_LIMIT { break; }`，:992 `"cut": rows.len() == FILES_LIMIT`）
- 现状：`rows.len()` 达到上限即标 `cut: true`，即使目录里正好只有 FILES_LIMIT 个可显示项（且 `.git`/越界项还会在 `continue` 前先占用 break 判断）。
- 问题/后果：边界情况下列表末尾被截断却未标 cut，或多标 cut 让前端显示“已截断”提示；属于可被测试固定的契约边界。
- 建议：用“是否还有可显示项未加入”的布尔标记替代长度相等判断，并跳过 `.git` 后再计数。

### F17 [低] `limits.rs`：`user_home()` 优先 `HOME`，Windows 下可能拿到 MSYS 风格路径
- 位置：crates/freehand-workbench/src/limits.rs:100-108（以及 workbench/get.rs:159-170 `expand_user` 同样先看 `HOME`）
- 现状：Windows 上 Git Bash 等环境会设置 `HOME=/c/Users/xxx`；`PathBuf::from("/c/Users/xxx")` 在 Windows 上不是 `C:\Users\xxx`，`places.push(home.join(".local").join("bin"))` 拼出的路径找不到 codex；`expand_user("~/x")` 也会生成 `/c/Users/xxx/x` 这样的“根相对”路径。
- 问题/后果：Windows 桌面用户从 Git Bash 启动时，Codex 查找与 `~` 展开失效（`limits` 显示 missing），属于跨平台不一致。
- 建议：Windows 分支优先 `USERPROFILE`（或对 `/c/...` 形式做 drive 转换），并让 `expand_user`/`user_home` 共用一个函数；补测试覆盖 Windows 下 `HOME=/c/Users/x`。

### F18 [低] `post.rs`：`write_private` 非 fsync、固定临时名、Windows 不收紧权限；凭据与配置两次写非事务
- 位置：crates/freehand-workbench/src/workbench/post.rs:484-509（:489 临时名 `.{name}.{pid}.tmp`，:495 `fs::write` 无 fsync，:498-506 权限仅 Unix）
- 现状：`set_api_key` 与 `write_settings` 是两个独立文件的两次写（save_connection :1470-1473 先 `set_api_key` 再 `write_settings`），失败时错误消息明说“credential change may already be saved”；临时文件在 Unix 上先以默认 umask 创建再 chmod 0600（存在短暂窗口）；Windows 完全不做 ACL 收紧，`auth.json` 中明文 key 依赖用户目录继承权限。
- 问题/后果：断电/崩溃可能丢最新 key（无 fsync，rename 后目录未同步）；Unix 上短暂可读窗口；跨文件非事务是已承认的权衡但应在接口层更明确；固定 pid 临时名在同进程同文件并发时靠锁串行，若未来新增调用点绕过锁会互相踩。
- 建议：复用 `fsutil::write_atomic_unique` 并在 Unix 用 `OpenOptions::mode(0o600)` 建临时文件；Windows 明确文档化 ACL 依赖；把“先写 auth 再写 config”的失败补偿写进测试。

### F19 [低] `snapshots.rs`：目录符号链接用 `remove_file` 删除，Windows 上会失败；`apply_plan` 部分失败不回滚
- 位置：crates/freehand-workbench/src/snapshots.rs:423-436（`Ok(_) => fs::remove_file(&target)?`）、:716-745（同类）；`apply_plan` :730-745 逐个文件写入，中途出错时前面已删/已写的文件不恢复
- 现状：`symlink_metadata` 对指向目录的符号链接返回 `is_dir()==false`，于是走 `remove_file`；Windows 上 `DeleteFileW` 对目录符号链接返回错误（`remove_dir` 才能删）。
- 问题/后果：Windows 仓库里含目录符号链接且该路径是被回滚的新增项时，撤销会报 IO 错误；且 `apply_plan` 已执行的部分修改不会回滚，用户看到 500 但工作树已被改了一半。
- 建议：删除前检测 `file_type().is_symlink()` 且链接目标为目录，用 `remove_dir`；`apply_plan` 先完成全部预检查（已有 `check_restore`），写入阶段记录已完成步骤以便失败时尽量恢复。

## 本轮迭代需求建议（按优先级，3-6 条，可落地、可验收）
1. **修 `tui/files.rs::git_files` 管道死锁并补大仓库回归测试**：等待前先起读取线程；验收标准——20k 文件目录下 `FileIndex::list()` < 1s 返回且不走 walk 回退（测试可用 fake git 输出 >1MB 断言）。
2. **统一所有持久化写为原子写 + 损坏不静默**：`snapshots::Store::save`、`history::store` 接入 `fsutil::write_atomic_unique`/加锁，`Store::entries` 解析失败返回可读错误；验收——单测注入半截 JSON，`checkpoint` 不覆盖旧索引、`undo` 报错可见。
3. **子进程输出有界化**：`workbench::run`、`snapshots::run_raw`、`clipboard::run_process` 在读取阶段即限制字节数（保留 stderr 尾 4000，并带 `cut` 标记）；验收——输出 100MB 的 fake 进程内存峰值有界、超时路径 kill+wait+join 无线程泄漏。
4. **收敛 TUI 宽度/转义/选区状态为单一实现**：删除 `selection::cell_width`/`selection::strip_ansi`/`commands::fit`，统一到 `log::cell_width`/`clean_line`/`layout::fit`；所有非选择动作清 `input_anchor`，`selected_input` 做边界夹取；验收——表驱动测试覆盖 emoji ZWJ/VS16/CJK 选区复制与“选中→Up/提交/移动”不 panic、不出脏选区。
5. **导出链接白名单加固**：`safe_url` 拒绝 `//`、`\`、盘符伪 scheme，收窄 `file:`；验收——单测覆盖 `//evil/share`、`\\evil\share`、`javascript:`、`data:text/html`、前导空格的 ` file:` 全部被拒绝或降级为纯文本。
6. **跨进程写串行化与失败回滚**：`catalog::write_cache` 加文件锁并让 `sync_lock` 按 home 分桶；`post::move_path`/`save_as` 失败时回滚目标并前置确认 `remove_dir_all`；验收——并发 sync 单测最终文件包含两批模型，模拟跨卷删除失败后重试不被“已存在”阻断。

## 未能覆盖/存疑
- `crates/freehand-workbench/src/mcp.rs`（1043 行）与 `export.rs`（2726 行，仅读了 `safe_url`/链接/图片/`store_image` 等段）未逐行通读：MCP 的 `expand`（`${NAME}` 环境展开是否会泄漏变量）、`kill_tree` 的 Windows 实现、HTTP 会话头处理、`post_and_stream` 的 SSE 解析边界都还需复核。
- `crates/freehand-tui/src/render.rs`（1591 行）、`app.rs` 中段（事件泵/命令回放/问题交互）、`log.rs` 折叠与搜索段只做了 grep 与局部阅读，未逐行核对与 `docs/06-impl-tui.md` 的契约差异。
- `crates/freehand-tui/src/theme.rs` 的 OSC 11 解析与 `terminal_input.rs::decode` 的非法 UTF-8 处理仅扫读，未验证边界用例。
- `workbench/mod.rs` 的 `idle_folder`/`records_for`/`worktree-remove` 的“活跃会话”检查依赖 `session.json` 中存在 `cwd` 字段（`freehand-server` 写入）；旧版本会话若缺该字段检查会静默失效——本轮未确认所有会话版本的 `session.json` 都带该字段（存疑）。
- `limits.rs` 的 `rpc_session` 在 Codex app-server 返回非 JSON 行时的跳过逻辑正确，但未验证 `reply` 与 `deadline` 竞争下的错误文案是否与上游逐字一致。
- 未运行任何 `cargo test`/`clippy`，以上均基于静态阅读；测试盲区已在各条“建议”中标注（尤其缺：大仓库补全、半截 JSON 的检查点、并发 sync、符号链接环 copy、emoji 选区、跨卷 move 失败）。
