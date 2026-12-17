# 审计报告：core/session/desktop-core

## 结论
本轮只读审计了 `crates/freehand-core/src`、`crates/freehand-session/src`、`crates/freehand-desktop-core/src` 共约 10.4k 行生产代码（逐文件通读 + 重点函数精读）。整体工程质量高：注释解释了每一处与 Python 上游的刻意对齐，大多数边界条件（UTF-8 字符计数、Python float repr、Windows 路径/verbatim、跨进程锁、原子写）已有明确实现和测试。**但仍发现 3 个高严重度问题**：Windows 下 `snapshot_store_under` 直接把 `canonicalize()` 的 `\?\` 路径拿去算哈希，与 Python 上游的 store 键分裂（破坏跨运行时契约）；`create_at` 在会话 ID 冲突时会静默覆盖已有会话的 `session.json`；`load_with_meta` 把"文件存在但读不出来"降级成空 transcript，下一次保存会覆盖真实数据。另有 7 个中等、6 个低严重度问题，集中在原子写实现重复（3 套）、读-改-写竞态、桌面的 URL/版本/资产校验、以及若干测试盲区。桌面端 `service_url_from_line` 只用字符串前缀判断 loopback，可被 `http://127.0.0.1:9@evil.com/?token=x` 绕过，属于契约与实现不一致。

## 发现（按严重度排序）

### F1 [高] `snapshot_store_under` 用 Windows verbatim 路径算哈希，与 Python 上游的 store 键不一致
- 位置：crates/freehand-session/src/paths.rs:216-234（`snapshot_store_under` / `hex16`）；对照 crates/freehand-core/src/paths.rs:40-60（`strip_verbatim`）
- 现状：`let resolved = workdir.canonicalize().unwrap_or_else(|_| workdir.to_path_buf());` 随后 `hex16(&resolved.to_string_lossy())`。Windows 上 `std::fs::canonicalize` 返回 `\?\C:\...` 形式，代码没有调用现成的 `freehand_core::paths::strip_verbatim_path`/`normalize_path`。文档注释却说这是 `Path.resolve()` 的移植、且"两个名字指向同一文件夹共享一个 store"。
- 问题/后果：Windows 下键 = sha256(`\?\C:\work`)[:16]，Python 的键 = sha256(`C:\work`)[:16]，**同一个工作目录在 Rust 和 Python 侧落到两个不同的快照仓库**，快照历史互相看不到；且 Rust 侧同名目录（如 `E:\Agent\FreeHand-rs` 与 `E:\Agent\FreeHand-rs\`）虽然 `canonicalize` 一致，但与 POSIX 主机上生成的 `snapshots.json` / 仓库目录名也不一致。此外 `resolved.file_name()` 对 verbatim 形式仍能取到名字，掩盖了问题。
- 建议：`let resolved = freehand_core::paths::strip_verbatim_path(&workdir.canonicalize().unwrap_or_else(|_| workdir.to_path_buf()));`，并补一个测试：在 Windows 上断言 `hex16` 的输入不含 `\?\`、且 `snapshot_store_under(home, r"E:\x") == snapshot_store_under(home, r"e:\x\.")`，同时加一条与 Python fixture 的键比对。

### F2 [高] `create_at` 在 ID 碰撞时静默覆盖已有会话
- 位置：crates/freehand-session/src/store.rs:612-629（`create_at`），配合 store.rs:355-359（`write_meta` 用 `fs::write`）
- 现状：`let dir = root.join(&id); fs::create_dir_all(&dir)?;` 后 `write_meta(&dir, &meta)`。`create_dir_all` 对已存在目录成功返回；`fs::write` 直接截断重写 `session.json`。
- 问题/后果：会话 ID 是 `YYYYMMDD-HHMMSS-6位hex`（秒级时间戳 + 24 bit 扩展），同一秒内 `create_at` 被调用且后缀碰撞时（测试注入固定 suffix、fork 的注入、或随机碰撞），新会话会静默清空既有会话的 `session.json`（丢失 cwd/title/preview，且不会报错）。Python 的 `mkdir(exist_ok=False)` 会抛 `FileExistsError`，行为不一致。`write_meta` 还是非原子的 `fs::write`，即使新建目录也有半写窗口。
- 建议：改用 `fs::create_dir(&dir)`（已存在即报 `AlreadyExists`），或先 `create_dir_all(root)` 再 `create_dir(&dir)`；碰撞时重试随机后缀（有界 3 次）；统一走 `atomic_write_json` 而不是 `fs::write`。

### F3 [高] `load_with_meta` 把读取错误降级成空 transcript，后续保存会覆盖真实文件
- 位置：crates/freehand-session/src/transcript.rs:366-381（`load_with_meta`）
- 现状：`let raw = std::fs::read(&path).unwrap_or_default();` —— 注释写"A read error is treated like an unreadable payload"。但 `path.exists()` 为真时若 `read` 失败（权限、被独占、瞬时 I/O 错误），`raw` 为空字节 → `parse_transcript_items` 失败 → `store.items = last_good or []`、`transcript_sha = ""`。
- 问题/后果：进程随后正常跑一轮并 `save_transcript`（`transcript_sha` 为空迫使重写）时，会用 `last_good` 或空白内容覆盖仍然存在但暂时读不到的 `transcript.json`，把**可恢复的瞬时 I/O 错误变成永久数据丢失**。`load_transcript_if_edited`（transcript.rs:403-407）对同一错误是 `Err(error)` 传播，两条加载路径语义不一致。
- 建议：区分 `NotFound`（可降级/回退 last_good）与其它 `io::Error`（向上返回 `Err`，或在 `TranscriptStore` 上标记只读/禁止保存）；至少不要在读取失败时把 `transcript_sha` 清空并允许写回。补一条测试：mock 只读/被独占的 transcript 文件，断言不会丢失原内容。

### F4 [中] 桌面端 `service_url_from_line` 用字符串前缀判断 loopback，可被 userinfo 绕过
- 位置：crates/freehand-desktop-core/src/lib.rs:23-41
- 现状：`if !url.starts_with("http://127.0.0.1:")` 与 `if !url.contains("token=")`。`http://127.0.0.1:9@evil.com/?token=x` 以 `http://127.0.0.1:` 开头且含 `token=`，通过全部检查；`?xtoken=x` 也满足 `contains("token=")`。函数文档宣称的三条检查是"loopback、带 token、是 JSON"。
- 问题/后果：该字符串会被当作 webview 的首个加载地址；若本地服务输出被污染/替换（或 stdout 混入别的行），窗口会加载外部源，dev 模式下该源可能继承 IPC 桥。与契约（"did not stay on this machine"）不一致。
- 建议：用 `url::Url::parse` 解析后校验 `scheme == "http"`、`host_str() == Some("127.0.0.1")`、`port().is_some()`、`query_pairs().any(|(k, v)| k == "token" && !v.is_empty())`；补 `http://127.0.0.1:1@evil.com/?token=x` 与 `?xtoken=x` 的拒绝用例。

### F5 [中] 桌面端更新源在无匹配资产时回退到 `assets.first()`，会把源码包当安装包
- 位置：crates/freehand-desktop-core/src/lib.rs:116-137（`feed_from_github_release`）
- 现状：`.find(...setup...)` → `.or_else(|| assets.iter().find(matches_platform))` → `.or_else(|| assets.first())`。当发布里没有当前平台资产时，返回第一个任意资产（常见是 `-src.zip`），`sha256` 为空字符串，`url` 指向 zip。
- 问题/后果：调用方拿到一个看似合法的 feed 去下载/校验/执行，失败点被推迟到"下载完或校验时"，错误信息难懂；更糟的是 `sha256` 为空可能被校验逻辑当成"无摘要"而跳过完整性校验。
- 建议：没有平台匹配资产时返回 `None`（或返回带明确 `error` 字段的 feed），不要回退到 `assets.first()`；`url`/`sha256` 为空时也返回 `None` 或拒绝 `is_release_asset_url`。补"assets 只有 zip"的用例。

### F6 [中] 原子写有三套实现，`store::atomic_write_json` 缺少目录 fsync，`write_meta` 完全非原子
- 位置：crates/freehand-session/src/store.rs:355-359（`write_meta` 用 `fs::write`）、store.rs:371-402（`atomic_write_json`，自行拼 `.name.pid.rand.tmp` + 文件 `sync_all`，但不 `sync_parent`）；对照 crates/freehand-core/src/fsutil.rs:34-91（`write_atomic`/`write_atomic_unique` + `sync_parent`）、crates/freehand-core/src/copilot.rs:284-311（`remember` 自写第三套）
- 现状：`atomic_write_json` 与 `fsutil::write_atomic_unique` 逻辑几乎一样，但重写 `session.json`/`meta.json`/`messages.json`/`models.json`/`config.json` 这条最关键的路径没有目录 `fsync`（`fsutil` 在 Unix 上做了）。`write_meta` 用 `fs::write`，既非原子也不 fsync。
- 问题/后果：三套实现会漂移（例如将来 `fsutil` 加了目录 fsync/Windows 重试，`store` 不会跟上）；`meta.json`/`session.json` 的 rename 在崩溃时可能丢目录项，正是 ftrace 注释里说要防的"session 消失"。重复代码也是维护负担。
- 建议：`store::atomic_write_json` 改为 `freehand_core::fsutil::write_atomic_unique(path, bytes)`、`write_meta` 改走 `atomic_write_json`、`copilot::remember` 改走 `write_atomic_unique`（保留它的两键裁剪逻辑）；删掉重复的 tmp 命名/rename 代码。

### F7 [中] `update_body` 对 `session.json` 的读-改-写无锁，`title`/`preview` 可互相覆盖
- 位置：crates/freehand-session/src/store.rs:813-826（`update_body`，`set_title`/`set_preview` 都走它）
- 现状：`fs::read_to_string` → 解析 → `map.insert(key, value)` → `atomic_write_json`。没有 `session.lock` 或 `config.lock`，且"读-改-写"不是事务。
- 问题/后果：两个写入者（如运行时写 `preview`、web 端改名写 `title`，或两个 CLI）交错时后写者会用自己读到的旧对象覆盖前者的字段，出现"标题被改名后又莫名消失"的丢更新。`meta.json`/`transcript.json` 有 session 锁约定，`session.json` 这里没有。
- 建议：在 `update_body` 内按 `LockKind::Session`（或专门的 `session.json` 锁）取锁后再读改写；或改为只更新一个字段的原地补丁写入（同样需要锁）。补并发测试（两线程分别 set_title/set_preview，断言两字段都在）。

### F8 [中] `version_newer` 遇到非数字段/预发布后缀当 0，语义不安全
- 位置：crates/freehand-desktop-core/src/lib.rs:68-80
- 现状：`text.split('.').map(|part| part.trim().parse::<u64>().unwrap_or(0))`。`tag_name` 来自 GitHub，常见 `0.1.6-rc.1`、`v0.1.5.26-beta`。
- 问题/后果：`0.1.6-rc.1` 解析为 `[0,1,6]`（`"6-rc"` → 0 → `[0,1,0]`），会被判成比 `0.1.5` 老/相等；`0.1.5.26-beta` 变 `[0,1,5,0]` 永远不比 `0.1.5.26` 新。若发布流程往 GitHub 推预发布标签，"检查更新"会给出错误结论（要么误报更新、要么永久错过）。另外 `version_newer("", "0.1.5")` 返回 false 可以接受，但没有对空/垃圾 tag 的拒绝。
- 建议：解析时若任一段含有非 `[0-9]` 字符则返回 `None`（调用方视为"不是更新"并记录）；或显式识别 `-` 后缀并按 semver 预发布规则排序。补 `0.1.6-rc.1`、`0.1.5.26-beta`、`v0.1.10` 用例。

### F9 [中] `settings.rs` 未移植 `compaction` 校验，与上游 `read_settings` 契约不一致（自述的缺口）
- 位置：crates/freehand-session/src/settings.rs:3-8（模块文档）、81-114（`read_settings_under`）
- 现状：文档明确写 `read_settings` 上游会 `compaction.validate`，这里没做；坏 `compaction` 对象会被当合法设置读入并继续写回。
- 问题/后果：与 Python 行为分歧：上游会拒绝并给出可读错误、保留旧设置；这里会带着非法 compaction 配置启动会话，失败点后移到 agent 运行时或产生静默降级。属于"已知未完成"但没有跟踪测试。
- 建议：在 `freehand-session` 内实现最小的 compaction 形状校验（键/类型/范围），在 `read_settings_under` 里调用并复用同样的 `SettingsError`；补一条"坏 compaction 被拒绝且不覆盖 config.json"的测试。

### F10 [中] `fork_with` 中途失败会留下孤儿会话目录，且 `copy_dir` 跟随符号链接
- 位置：crates/freehand-session/src/store.rs:682-780（`fork_with`）、783-795（`copy_dir`）
- 现状：`create_at` 先建目录 + `session.json`，之后逐个 `fs::copy` / `copy_dir` / `atomic_write_json` / `save_transcript`，任何一步 `?` 返回都会留下一个半成品会话目录（`session.json` 已存在但无 transcript/meta）。`copy_dir` 用 `entry.file_type()?.is_dir()`，对符号链接返回 false → 走到 `fs::copy`，会**跟随链接复制目标内容**（可能复制到树外的大文件或循环链接）。
- 问题/后果：fork 失败后 `list()` 可能把半成品当成正常会话，或留下不可见垃圾目录需手工清理；符号链接处理与注释“no symlinks in either”不符，恶意/意外链接可导致复制越界或无限递归。
- 建议：fork 失败时 `let _ = fs::remove_dir_all(&new);`；`copy_dir` 用 `fs::symlink_metadata` 判定，遇到 symlink 时复制链接本身或直接报错。补“fork 中途失败不留目录”和“images 下存在符号链接”的用例。

### F11 [低] `link_over` 在 rename 失败时留下 `.tmp` 文件
- 位置：crates/freehand-session/src/transcript.rs:195-202
- 现状：`hard_link(from, &tmp)` 成功后 `std::fs::rename(&tmp, to)` 直接返回，失败时未删除 `tmp`（与 `fsutil::write_through` 的清理不一致）。
- 问题/后果：`.state/transcript.last_good.json.tmp` 残留，占用与 transcript 等大的磁盘空间（transcript 常含内联图片，数 MB）；`link_over` 下次会先删它，但若之后不再保存就是长期残留。
- 建议：`rename` 失败分支 `let _ = std::fs::remove_file(&tmp);` 再返回错误。

### F12 [低] `copilot::remember` 的 Windows 回退路径先删目标再改名，存在“无文件”窗口
- 位置：crates/freehand-core/src/copilot.rs:302-310
- 现状：`rename` 失败时 `remove_file(&path)` 然后 `rename(&temp, &path)`；写文件用 `std::fs::write` 无 `sync_all`；`remember` 吞掉所有 I/O 错误。
- 问题/后果：回退路径崩溃/断电时会丢 `copilot-status.json`（可用性判断降级）；与 F6 同属“多套原子写”。文档已声明忽略错误，但未声明无 fsync。
- 建议：复用 `fsutil::write_atomic_unique`；若必须保留回退，至少先改名到备份再替换。

### F13 [低] `is_release_asset_url` 未拒绝百分号编码/反斜杠路径穿越
- 位置：crates/freehand-desktop-core/src/lib.rs:141-146
- 现状：只检查 segment 为空或等于 `..`；`..%2f..%2f`、`%2e%2e`、`` 都能通过；前缀允许任意 `releases/download/<任意 tag>/...`。
- 问题/后果：当前只作为“跳过未签名更新开关”的白名单，域名固定在 github.com，可利用面小；但白名单语义弱于文档“this project's own release assets”。
- 建议：按 `/` 切段后每段做一次百分比解码再判断 `..`/空，并拒绝段内的 `%`、``；或解析 URL 校验 host + 路径前缀。

### F14 [低] `installer_path_allowed` 允许 home 下任意 `.exe`，且存在检查-执行 TOCTOU
- 位置：crates/freehand-desktop-core/src/lib.rs:151-172
- 现状：`inside(temp) || inside(home)`（整个 `$FREEHAND_HOME`，含 `sessions/`、`trash/`）且只按扩展名过滤；`canonicalize` 之后到真正 `spawn` 之间文件可被替换。
- 问题/后果：页面提供路径的能力比“安装器只在专门更新目录”更宽；会话目录里落下的 `.exe` 也在允许执行范围内，纵深防御变弱。
- 建议：收紧到 `$FREEHAND_HOME/updates/` 或 `%TEMP%/freehand-updates/`；执行前校验哈希/大小或复用已打开句柄。

### F15 [低] `tools::timeout_is_seconds` 用 `char::is_numeric`，比 Python `str.isdigit()` 更宽
- 位置：crates/freehand-core/src/tools.rs:155-166
- 现状：注释说对应 `str.isdigit()`，但 `char::is_numeric` 对 `½`、`⅓` 等 `No`/`Nl` 类别也返回 true（Python `"½".isdigit()` 为 False、`"²".isdigit()` 为 True）。
- 问题/后果：`timeout_s: "½"` 这里判合法，后续解析可能落到 0 或报错，属于与上游校验不一致的边角。
- 建议：改为 `c.to_digit(10).is_some() || c == '²' || c == '³' || c == '¹'` 或按 Unicode `Nd` 判定；补 `"½"` 拒绝用例。

### F16 [低] `py_round_1` 对 NaN/Inf 静默返回 JSON `null`
- 位置：crates/freehand-session/src/transcript.rs:511-513
- 现状：`serde_json::from_str(&format!("{value:.1}")).unwrap_or(Value::Null)`；`now - t0` 若为 NaN/Inf 会得到 `"NaN"`/`"inf"` 解析失败 → `Value::Null` 写入 `meta.json` 的 `elapsed_s`。
- 问题/后果：`elapsed_s` 变成 null（Python 会抛 `OverflowError`/`ValueError`），静默降级掩盖了 t0 被破坏的事实。
- 建议：返回 `Result` 或对非有限值回退 `0.0` 并记录告警；补 NaN/INFINITY 用例。

### F17 [低] 锁的 deadline 计算可能溢出 panic
- 位置：crates/freehand-core/src/lock.rs:64（`Instant::now() + Duration::from_millis(timeout_ms)`），同类 lock.rs:415、lock.rs:445
- 现状：`timeout_ms: u64` 来自调用方，`Instant + Duration` 在极大值上会 panic。
- 问题/后果：`u64::MAX` 可触发 panic（取决于调用方是否透传配置值）。
- 建议：用 `Instant::now().checked_add(...)`，溢出时按无期限/最大值处理。

### F18 [低] transcript 缩进序列化器与 `jsonpy` 重复实现，存在漂移风险
- 位置：crates/freehand-session/src/transcript.rs:101-158 对照 crates/freehand-core/src/jsonpy.rs:235-277
- 现状：两处逐行实现相同的 `indent=1` 规则，transcript 版为“不 clone items”另写一份。
- 问题/后果：一旦漂移，`transcript.json` 与 `meta.json` 字节格式不一致，`transcript_sha` 与 Python 对不上。
- 建议：给 `jsonpy` 增加可复用的数组缩进入口，transcript 只负责包 `{"items": ...}` 头尾；用同一 fixture 同时断言两者。

### F19 [低] 测试盲区
- 位置：crates/freehand-session/src/paths.rs:336-351、crates/freehand-session/src/store.rs（无 create_at 碰撞测试）、crates/freehand-desktop-core/src/lib.rs:188-334
- 现状：`snapshot_store` 测试只断言 key 长度 16 与十六进制，不校验与 Python 一致、不校验 Windows 上无 `\?`；`create_at`/`atomic_write_json` 没有碰撞和读失败测试；desktop-core 没有 userinfo 绕过、预发布版本、无平台资产、符号链接安装器用例。
- 问题/后果：上述 F1/F2/F3/F4/F5/F8 都能在现有测试全绿时存在。
- 建议：按各条建议补齐用例，并把 F1 的 key 纳入 `tools/gen_fixtures.py` 的 parity fixture。
## 本轮迭代需求建议（按优先级，3-6 条，可落地、可验收）

1. **修复快照仓库键的 Windows verbatim 偏差（F1）**：`snapshot_store_under` 在 `canonicalize` 后调用 `strip_verbatim_path`。验收：Windows 上 key 与 Python `Path.resolve()` 结果一致（fixture 对照）；新增测试断言输入不含 `\?`、同一路径的大小写/尾分隔符变体得到同一 store。
2. **让会话创建与会话文件更新安全（F2、F7、F6）**：`create_at` 用 `fs::create_dir` + 有界重试；`write_meta`/`atomic_write_json` 统一走 `fsutil::write_atomic_unique`（含目录 fsync）；`update_body` 加锁。验收：并发 set_title/set_preview 不丢字段；预建同名目录时 `create_at` 返回 `AlreadyExists` 而非覆盖；`store.rs` 不再自写 tmp/rename。
3. **修复 transcript 读取失败的静默降级（F3、F11）**：`load_with_meta` 区分 `NotFound` 与其他 I/O 错误并上抛（或标记只读）；`link_over` 失败清理 tmp。验收：模拟 `transcript.json` 不可读时不会用 last_good/空内容覆盖它，并有对应单测。
4. **加固桌面的 URL / 版本 / 更新源校验（F4、F5、F8、F13、F14）**：`service_url_from_line` 改为 `Url::parse` 严格校验 scheme/host/port/token；`feed_from_github_release` 无平台资产返回 `None` 且要求非空 `sha256`；`version_newer` 拒绝非数字标签；`is_release_asset_url` 解码后再校验；`installer_path_allowed` 收紧到专门更新目录。验收：每个反例都有拒绝单测。
5. **补齐 `compaction` 设置校验（F9）与 fork 失败清理（F10）**：`read_settings_under` 拒绝非法 compaction 且不覆盖文件；`fork_with` 失败时删除新建目录，`copy_dir` 不跟随符号链接。验收：坏 compaction 返回 `SettingsError`；失败的 fork 不在 `sessions/` 留下目录。
6. **收尾小项（F15、F16、F17、F18）**：`timeout_is_seconds` 精确对齐 Python `isdigit`；`py_round_1` 处理非有限值；锁 deadline 用 `checked_add`；合并 transcript/jsonpy 的缩进序列化。验收：各自新增单测，缩进输出用同一 fixture 断言相等。

## 未能覆盖/存疑
- `crates/freehand-core/src/copilot.rs` 的 `Bridge::request_loop` / 空闲定时器 / 读写线程（约 300 行）只读了启动与状态文件部分，未逐行核查并发与超时取消竞态；`invoke`/`invoke_with` 边界未核对。
- `crates/freehand-core/src/py.rs` 中段（`py_repr`/`py_repr_value`/`py_int` 等）与 `crates/freehand-core/src/jsonpy.rs` 的 `py_float_repr` 中段因输出截断未完整读取，仅在测试覆盖范围内推断正确性。
- `crates/freehand-session/src/presets.rs` 只读了前 140 行与 300-520 行，23 个 `Service` 表的数据（地址/模型名）未与上游逐条比对；`service_settings`/`service_of` 之后部分未读。
- `crates/freehand-session/src/models.rs` 的 `sync_catalog` 剩余部分（560 行之后）未读完。
- `crates/freehand-core/src/modelmetadata.rs` 的前 340 行与 560 行之后仅通过 grep 与局部阅读核对，未逐行读完。
- 未运行任何 cargo test/build（按约束），结论基于静态阅读；F1 的 Windows `canonicalize` 行为依据既有模块注释（`freehand-core/src/paths.rs` 模块文档），未做本机实测。
