// UI chrome only. Messages, code, paths, terminal output and model/provider diagnostics are never translated.
(() => {
  const zh = {
    "Saved connections": "已保存的连接", "Connection name": "连接名称", "Service preset": "服务预设",
    "Context window": "上下文窗口", "Output token limit": "输出 Token 上限",
    "Override model ID": "覆盖模型 ID", "Override reasoning_effort": "覆盖推理强度",
    "Override context_window": "覆盖上下文窗口", "Override max_output_tokens": "覆盖输出 Token 上限",
    "Override request_extra": "覆盖请求参数", "Custom compatible service": "自定义兼容服务",
    "ChatGPT sign-in": "ChatGPT 登录", "Ollama (local)": "Ollama（本地）", "LM Studio (local)": "LM Studio（本地）",
    "Current connection": "当前连接", "Gateway": "网关",
    "Through your gateway": "通过你的网关", "Authentication": "认证方式",
    "Endpoint key": "接口密钥", "Available models": "可用模型",
    "Collapse queued message": "收起排队消息",
    "Waiting messages": "待发送消息", "Queued for after this session": "排队中，当前会话完成后发送",
    "Waiting to be sent": "等待发送",
    "Starting the conversation…": "正在开始会话…", "Go back": "回到那里",
    "Message not sent. It is kept as a draft where you wrote it.": "消息未发送，已保存为原处的草稿。",
    ["This running service cannot queue a separate turn. Your message has not been sent. "
      + "Wait for running tasks to finish, then restart the local service; reloading the window is not enough."]:
      "当前本地服务不支持排队到下一轮，消息尚未发送。请等待正在运行的任务结束后重启本地服务；仅刷新窗口不够。",
    "Confirm undo": "确认回退", "Confirm": "确认", "Revert file changes": "同时回退文件改动",
    "The conversation will go back to before this message.": "对话将回退到这条消息发送之前。",
    "No file changes to revert.": "没有需要回退的文件改动。",
    "No saved file checkpoint for this message.": "这条消息没有保存文件检查点，仅回退对话。",
    "The file checkpoint is still being saved. Only the conversation will be undone.":
      "文件检查点仍在保存中，本次仅回退对话。",
    "File preview unavailable. Your selection has not changed.": "暂时无法预览文件改动，已保留你的回退选项。",
    "Files are checked again when you confirm.": "确认时会再次检查文件是否可以安全回退。",
    "Some file changes may not be listed. Files are checked again when you confirm.":
      "部分文件改动可能未列出，确认时会再次检查文件是否可以安全回退。",
    "The service returned an invalid file preview.": "本地服务返回的文件预览格式不正确。",
    ["This running service cannot preview this message. You can still choose whether to revert files; "
      + "they will be checked when you confirm."]: "当前本地服务不支持预览这条消息。你仍可选择是否回退文件，确认时会检查。",
    "Another conversation is working in this folder. Only the conversation will be undone.":
      "另一个会话正在使用此目录，本次仅回退对话。",
    "Search": "搜索", "Filter sessions": "筛选会话", "Navigation": "导航",
    "More actions…": "更多操作…", "Export…": "导出…", "Loading changes…": "正在加载改动…",
    "Archived conversations": "已归档会话", "Search in the sidebar": "在侧栏中搜索",
    "Connect a model to start": "连接模型即可开始", "Welcome to FreeHand-rs": "欢迎使用 FreeHand-rs",
    "Give the model a freehand.": "让模型放手去做。",
    "Your model. Your files. Room to get things done.": "用你选择的模型，在你的文件里，把想法变成成果。",
    "Local file": "本地文件", "Attached files": "附件",
    "Add images or files (or paste, or drop them here)": "添加图片或文件（也可以粘贴或拖入）",
    "Ask anything, or describe a task": "问个问题，或描述你想完成的任务",
    "Each conversation has its own local folder": "每个会话都有自己的本地工作目录",
    "General": "通用", "Tools & connections": "工具与连接", "Workspace & data": "工作区与数据",
    "Application": "应用", "Settings sections": "设置分类", "Settings section": "设置分类",
    "Close settings": "关闭设置", "Workspace": "工作区", "Workspace tools": "工作区工具",
    "Workspace overview": "工作区总览", "Hide terminal": "隐藏终端",
    "Language": "语言", "Font": "字体", "Density": "密度", "Keyboard shortcuts": "快捷键",
    "Settings": "设置", "Account": "账户", "Defaults": "默认选项", "MCP servers": "MCP 服务",
    "Skills": "技能", "About": "关于", "Close": "关闭", "Cancel": "取消", "OK": "确定", "Save": "保存",
    "Remove": "移除", "Delete": "删除", "Replace": "替换", "Continue": "继续", "Open": "打开",
    "Copy path": "复制路径", "Refresh": "刷新", "Copy": "复制", "Download": "下载", "Preview": "预览",
    "Open in app": "用应用打开", "File preview": "文件预览", "Rendered": "预览", "Source": "源码",
    "Show in Finder": "在 Finder 中显示", "Show in folder": "显示所在文件夹",
    "Show rendered HTML": "显示 HTML 渲染结果", "Show HTML source": "显示 HTML 源码",
    "Show rendered Markdown": "显示 Markdown 渲染结果", "Show Markdown source": "显示 Markdown 源码",
    "No project": "无项目", "New conversation": "新建会话", "Projects": "项目",
    "Load earlier messages": "加载更早的消息",
    "Conversations": "会话", "Go anywhere": "快速跳转", "Search sessions": "搜索会话", "Quick switcher": "快速切换",
    "Files": "文件", "Git": "Git", "Terminal": "终端", "Activity": "活动", "More…": "更多…",
    "Loading…": "加载中…", "Try again": "重试", "Workbench": "工作台", "Working files": "工作文件",
    "Conversation data": "会话数据", "All files": "全部文件", "Changed files": "改动文件", "Name": "名称",
    "Recently modified": "最近修改", "Folder": "文件夹", "Editor": "编辑器", "Save as…": "另存为…",
    "Feedback": "反馈", "Review feedback": "评审反馈", "Comment / feedback": "评论 / 反馈",
    "Changes": "改动", "History": "历史", "Branches": "分支", "Worktrees": "工作树", "Remotes": "远程仓库",
    "Stage selected": "暂存所选文件", "Unstage": "取消暂存", "Discard unstaged…": "丢弃未暂存改动…",
    "Commit message": "提交说明", "Commit staged": "提交暂存改动", "Staged": "已暂存", "Stashes": "贮藏",
    "Working tree clean": "工作目录干净", "No commits yet.": "还没有提交。", "No stashes": "没有贮藏",
    "Fetch": "获取", "Pull": "拉取", "Push": "推送", "Switch": "切换", "Merge…": "合并…",
    "Remove…": "移除…", "Create & switch branch…": "新建并切换分支…", "Add remote…": "添加远程仓库…",
    "Open project": "打开项目", "New isolated worktree…": "新建隔离工作树…",
    "Stash (including untracked)": "贮藏（含未跟踪文件）", "Pop stash": "恢复最近的贮藏",
    "New terminal": "新建终端", "Interrupt": "中断", "Clear screen": "清屏", "Close terminal…": "关闭终端…",
    "Terminal input": "终端输入", "Connect / reload": "连接 / 重载", "Open in browser": "在浏览器中打开",
    "Desktop": "桌面", "Mobile": "手机", "Local development server": "本地开发服务器",
    "Running": "运行中", "Failed / interrupted": "失败 / 中断", "Needs review": "待查看", "All": "全部",
    "Mark reviewed": "标记已查看", "Stop": "停止", "Clean up…": "清理…", "Restore": "恢复",
    "Delete permanently…": "永久删除…", "Trash is empty.": "废纸篓为空。", "No managed workspaces yet.": "暂无托管工作空间。",
    "This month": "本月", "Last 7 days": "最近 7 天", "All time": "全部时间", "Protocol": "协议",
    "Default model": "默认模型", "Custom API endpoint": "自定义 API 地址", "API key environment variable": "API 密钥变量名",
    "Persistent": "持续推理",
    "Persistent can run for up to 24 hours and may cost more.": "持续推理最长可运行 24 小时，费用可能更高。",
    "Reasoning effort": "推理强度", "Shell timeout (seconds)": "终端命令超时（秒）",
    "Retry wait cap (seconds, optional)": "累计重试等待上限（秒，可选）", "Save defaults": "保存默认配置",
    "HTTP request retries": "HTTP 请求重试次数", "Stream reconnect retries": "流中断重试次数",
    "Stream idle timeout (milliseconds)": "流空闲超时（毫秒）", "Wait for network recovery": "等待网络恢复",
    "On": "开启", "Waiting for network": "正在等待网络恢复", "Retrying request": "正在重试请求",
    "Retrying empty reply": "正在重试空回复", "Reconnecting": "正在重新连接", "Retrying now": "正在重试",
    "Falling back from WebSockets to HTTPS transport.": "正在从 WebSocket 切换到 HTTPS 连接。",
    "Connection interrupted — reconnecting…": "连接中断，正在重新连接…",
    "Gateway JSON (api_base, api_key_env)": "网关配置 JSON（api_base、api_key_env）",
    "Extra request parameters (JSON)": "额外请求参数（JSON）", "Shell environment policy (JSON)": "Shell 环境策略（JSON）",
    "Custom endpoint API key (optional; kept in credential storage)": "自定义服务 API 密钥（可选，保存到凭据库）",
    "Skill name": "技能名称", "New skill": "新建技能", "Save skill": "保存技能", "Edit": "编辑",
    "Import SKILL.md": "导入 SKILL.md", "Your instructions": "你的指令",
    "Endpoint & gateway": "服务地址与网关", "Language & shortcuts": "语言与快捷键",
    "Service health & recovery": "服务健康与恢复", "System": "跟随系统", "Monospace": "等宽字体", "Serif": "衬线字体",
    "Comfortable": "舒适", "Compact": "紧凑", "Font size": "字号", "Default editor": "默认编辑器",
    "Sidebar": "侧栏", "Reset shortcuts": "重置快捷键", "Press keys…": "按下快捷键…",
    "Copy diagnostics": "复制诊断信息", "Flush drafts": "立即保存草稿", "Export current draft": "导出当前草稿",
    "Restart service…": "重启服务…", "Check for updates": "检查更新", "Configuration: valid": "配置文件有效",
    "Draft storage is connected.": "草稿存储已连接。",
    "Back up and reset invalid configuration": "备份并重置无效配置", "Theme": "主题", "Light": "浅色", "Dark": "深色",
    "Notifications": "通知", "Off": "关闭", "Full": "完整", "Titles": "仅标题", "Model": "模型",
    "Connect": "连接", "Sign out": "退出登录", "Sign in": "登录", "Add a server": "添加服务",
    "Environment (or headers, for an address): NAME=VALUE, separated by spaces": "环境变量（或 HTTP 请求头）：NAME=VALUE，空格分隔",
    "The command that starts it, or its address": "启动命令或服务地址", "Add": "添加",
    "Export": "导出",
    "Undo these": "撤销这些改动", "Nothing here. Running, failed and unread conversations appear automatically.":
      "暂无任务。运行中、失败和未读会话会自动显示在这里。",
    "Choose New terminal to start a shell in this conversation's folder.": "点击“新建终端”，在当前会话的工作文件夹启动 Shell。",
    "If framing is blocked by the development server, open it in your browser instead.":
      "如果开发服务器禁止内嵌显示，请改用浏览器打开。",
    "Local session estimates, not a provider bill or remaining subscription quota.":
      "本机会话的估算用量，不是服务商账单或订阅剩余额度。",
    "Read only · first 1,000 rows / 100 columns": "只读预览 · 最多显示 1,000 行、100 列",
    "Some models have unknown pricing; totals are incomplete.": "部分模型价格未知，总额不完整。",
    "Sent while the model worked": "在模型工作时发送",
    "Send": "发送",
    "Stopped": "已停止",
    "Loading file…": "正在加载文件…",
    "Could not load this image.": "无法加载此图片。",
    "View all conversations": "查看全部会话", "View all sessions": "查看全部会话",
    "View all projects": "查看全部项目", "All projects": "全部项目",
    "Back to previous list": "返回上一级", "Search conversations": "搜索会话",
    "Today": "今天", "Yesterday": "昨天", "Previous 7 days": "此前 7 天",
    "Earlier": "更早", "Recently active": "最近活跃", "No matches": "没有匹配项",
    "No projects yet": "还没有项目",
    "Give the model a freehand!": "放手让模型去做！",
    "Connect a model": "连接模型",
    "One loop, one bash tool, and a transcript the model edits itself.": "一个循环，一个 bash 工具，一份模型自己编辑的记录。",
    "Work in": "工作于",
    "Revert this file…": "还原此文件…", "Revert entire file": "还原整个文件", "Put them back": "找回改动",
    "The model will be notified with your next message.": "你发送下一条消息时，模型会得知这次操作。",
    "The checkpoint changed. Review the latest changes and try again.": "检查点已更新，请查看最新改动后重试。",
    "The files could not be restored: The selected files changed. Review the latest changes and try again.":
      "无法还原：所选文件已更改，请查看最新改动后重试。",
    "This file recovery is no longer available.": "这次文件恢复已失效。",
    "Delete file": "删除文件", "Restore file": "恢复文件", "Undo restore": "撤销恢复",
    "This file was added after your last message. Deleting it removes all manual edits too.":
      "此文件是在你发送上一条消息后新增的。删除文件也会丢弃你手动做的所有修改。",
    "This restores the file as it was before your last message.": "文件将恢复到你发送上一条消息之前的状态。",
    ["This replaces the entire file with the version from before your last message. "
      + "Any later manual edits will be lost."]:
      "整个文件将还原到你发送上一条消息之前的状态，之后的手动修改也会丢失。",
    "The diff is long; only its beginning is shown.": "差异较长，仅显示开头部分。",
    "Copy the file's path": "复制文件路径",
    "Use": "使用",
    "Save & use": "保存并使用",
    "Credentials": "凭据",
    "Open the sign-in page": "打开登录页面",
    "Appearance": "外观",
    "Check": "检查",
    "None yet.": "暂无。",
    "File path copied": "已复制文件路径",
    "This document type has no inline preview. Download it or open it with an app instead.":
      "暂不支持预览此类文件，可以下载或使用默认应用打开。",
    "This is a binary file or not UTF-8 text. Download it or open it with an app instead.":
      "此文件是二进制文件或不是 UTF-8 文本，可以下载后查看。",
    "Preview in sidebar": "在侧栏预览", "Browse files": "浏览文件", "Preview unavailable": "暂时无法预览",
    "Previewed files": "已打开的文件",
    "Show PDF controls": "显示 PDF 工具栏", "Hide PDF controls": "隐藏 PDF 工具栏",
    "Open with default app": "用默认应用打开",
    "Open in Preview": "在预览中打开",
    "New session here": "在此新建会话",
    "Copy its path": "复制路径",
    "Remove from the sidebar": "从侧栏移除",
    "Export as a web page": "导出为网页",
    "Export as Markdown": "导出为 Markdown",
    "Add a project…": "添加项目…",
    "Additional folders…": "额外文件夹…", "Additional folders": "额外文件夹",
    "Add a folder…": "添加文件夹…", "Add a folder": "添加文件夹", "Remove folder": "移除文件夹",
    "Open a project to manage additional folders.": "打开项目以管理额外文件夹。",
    "No additional folders.": "没有额外文件夹。",
    "Choose a folder to remove it from @ completion.": "选择要从 @ 补全中移除的文件夹。",
    "Include files from this folder in @ completion.": "在 @ 补全中包含此文件夹中的文件。",
    "add a folder to @ file completion": "将文件夹添加到 @ 文件补全",
    "remove an additional folder from @ file completion": "从 @ 文件补全中移除额外文件夹",
    "Additional folder added": "已添加额外文件夹", "Additional folder removed": "已移除额外文件夹",
    "What the files changed": "文件改动",
    "Undo those changes": "撤销这些改动",
    "Go back to an earlier message": "回到更早的消息",
    "Look inside the model's context": "查看模型上下文",
    "Copy the last reply": "复制最后一条回复",
    "Copy working directory": "复制工作目录",
    "Copied": "已复制",
    "Copy image": "复制图片", "Download image": "下载图片", "Save image as…": "图片另存为…",
    "Image copied": "图片已复制", "Could not save this image.": "无法保存此图片。",
    "Copy reply": "复制回复",
    "Show it whole": "完整显示", "Image preview": "图片预览", "Preview image": "预览图片",
    "Previous image": "上一张", "Next image": "下一张",
    "Zoom in": "放大", "Zoom out": "缩小", "Zoom level": "缩放比例", "Actual size": "原始大小",
    "Fit": "适应", "Fit to window": "适应窗口", "Scroll to zoom · Drag to pan · Double-click to fit":
      "滚动缩放 · 拖动查看 · 双击适应窗口",
    "Could not reach the clipboard": "无法访问剪贴板",
    "Nothing to copy yet": "还没有可复制的内容",
    "Moved to the trash": "已移到废纸篓",
    "Key removed": "密钥已移除",
    "Branched into a new chat": "已分支为新会话",
    "Nothing to go back to yet": "还没有可回退的内容",
    "There is no session yet": "还没有会话",
    "No session yet": "还没有会话",
    "No file has changed since your last message": "自你上一条消息以来没有文件改动",
    "Finish signing in in your browser": "请在浏览器中完成登录",
    "Each new session gets its own local work folder. Files stay when you close the app.":
      "每个新会话都有自己的本地工作目录，关闭应用后文件仍会保留。",
    "/ commands · @ files · ! your own shell": "/ 命令 · @ 文件 · ! 你自己的 shell",
    "Insert": "插入",
    "insert now": "插入",
    "Queue": "排队",
    "Insert (Enter)": "插入（Enter）",
    "Queue (Enter)": "排队（Enter）",
    "Enter inserts this message after this turn. Click to queue it for after this session": "Enter 在当前回合后插入这条消息。点击改为排队，当前会话完成后发送",
    "Enter queues this message for after this session. Click to insert it after this turn": "Enter 排队，当前会话完成后发送这条消息。点击改为在当前回合后插入",
    "Enter inserts after this turn · ⌘Enter queues · Esc stops": "Enter 当前回合后插入 · ⌘Enter 排队 · Esc 停止",
    "Enter inserts after this turn · Ctrl+Enter queues · Esc stops": "Enter 当前回合后插入 · Ctrl+Enter 排队 · Esc 停止",
    "Enter queues after this session · ⌘Enter inserts · Esc stops": "Enter 当前会话完成后发送 · ⌘Enter 插入 · Esc 停止",
    "Enter queues after this session · Ctrl+Enter inserts · Esc stops": "Enter 当前会话完成后发送 · Ctrl+Enter 插入 · Esc 停止",
    "Enter queues after this session · Esc stops": "Enter 当前会话完成后发送 · Esc 停止",
    "Enter sends after this session · Esc stops": "Enter 当前会话完成后发送 · Esc 停止",
    "Sends after this session": "当前会话完成后发送",
    "Enter steers · ⌘Enter queues · Esc stops": "Enter 引导 · ⌘Enter 排队 · Esc 停止",
    "Enter steers · Ctrl+Enter queues · Esc stops": "Enter 引导 · Ctrl+Enter 排队 · Esc 停止",
    "Enter sends for the next step · ⌘Enter queues · Esc stops": "Enter 下一步读入 · ⌘Enter 排队 · Esc 停止",
    "Enter sends for the next step · Ctrl+Enter queues · Esc stops": "Enter 下一步读入 · Ctrl+Enter 排队 · Esc 停止",
    "Enter sends · ⌘Enter queues · Shift+Enter new line": "Enter 发送 · ⌘Enter 排队 · Shift+Enter 换行",
    "Enter sends · Ctrl+Enter queues · Shift+Enter new line": "Enter 发送 · Ctrl+Enter 排队 · Shift+Enter 换行",
    "Queued messages were not sent; they are back in the input.": "排队消息未发送，已放回输入框。",
    "Steer (Enter)": "引导（Enter）",
    "send; while working, steer": "发送；工作时引导",
    "Esc stops the model · Enter steers it as it works": "Esc 停止模型 · Enter 在其工作时引导它",
    "Esc stops the model · Enter queues a message for its next step": "Esc 停止模型 · Enter 为下一步排队一条消息",
    "Working in another FreeHand-rs window or terminal: followed here as it goes": "正在另一个 FreeHand-rs 窗口或终端中工作：这里同步显示",
    "Stopping…": "正在停止…",
    "Working": "工作中",
  "Install update": "安装更新", "Downloading update…": "正在下载更新…", "The installer is starting…": "正在启动安装程序…",
  "Downloading the update… The installer starts automatically after verification.": "正在下载更新，校验通过后将自动启动安装程序…",
    "The update could not be installed.": "无法安装更新。",
    "Worked": "已完成",
    "Back to latest ↓": "回到最新 ↓",
    "What should the model do?": "希望模型做些什么？",
    "Message to the model": "发给模型的消息",
    "Model and reasoning effort": "模型与推理强度", "(next turn)": "（下一轮）",
    "Attach images or files": "附加图片或文件",
    "Session menu": "会话菜单",
    "Rename (Enter or F2)": "重命名（Enter 或 F2）",
    "Find in this conversation": "在此会话中查找",
    "Search scope: Conversation": "搜索范围：对话",
    "Search scope: Include agent work": "搜索范围：包含执行过程",
    "Include agent work": "包含执行过程", "Search agent work →": "搜索执行过程 →",
    "Appearance & keys": "外观与快捷键",
    "Connections": "连接与参数",
    "Usage": "用量",
    "Workspaces": "工作空间",
    "Trash": "废纸篓",
    "Service health": "服务健康",
    "Install & edit skills": "安装与编辑技能",
    "Activity: running, failed and unread conversations": "活动：运行中、失败和未读的会话",
    "Pinned": "已置顶",
    "New session": "新建会话",
    "Split": "并排",
    "Wrap": "换行",
    "Undo": "撤销",
    "Added": "新增",
    "Changed": "修改",
    "Removed": "删除",
    "Rewind": "回退",
    "Branch": "分支",
    "Pin": "置顶",
    "Unpin": "取消置顶",
    "Archive": "归档",
    "Rename": "重命名",
    "Rename…": "重命名…",
    "Archive…": "归档…",
    "Delete…": "删除…",
    "Sessions, projects and actions": "会话、项目与操作",
    "Search sessions, projects and actions…": "搜索会话、项目和操作…",
    "Sessions": "会话",
    "Actions": "操作",
    "No title": "无标题",
    "(no title)": "（无标题）",
  };
  // strings with a number or a name in them
  const patterns = [
    [/^(\d+) of (\d+)$/, "$1 / $2"],
    [new RegExp("^(?:The files could not be restored: )?Cannot restore files: nested Git repository at "
      + "([\\s\\S]+)\\. The checkpoint does not contain its files or history\\. "
      + "No files were changed; checkpoints were kept\\. "
      + "Restore other files individually or use Git for this repository\\.$"),
    "无法还原文件：此操作会影响内嵌 Git 仓库「$1」。检查点未备份该仓库的文件和历史。"
      + "未改动任何文件，检查点已保留。请单独还原其他文件，或使用 Git 处理此仓库。"],
    [/^Read only · (.+)$/, "只读 · $1"],
    [/^Retrying in (\d+)s$/, "$1 秒后重试"],
    [/^Reconnecting (\d+\/\d+)$/, "正在重新连接 $1"],
    [/^Retrying request (\d+\/\d+)$/, "正在重试请求 $1"],
    [/^Retrying empty reply (\d+\/\d+)$/, "正在重试空回复 $1"],
    [/^Changes since “(.+)”$/, "自“$1”以来的改动"], [/^(\d+) files? · $/, "$1 个文件 · "],
    [/^ since “(.+)”$/, " 自“$1”以来"],
    [/^Worked for (\d+)h (\d+)m$/, "已工作 $1 小时 $2 分"],
    [/^Worked for (\d+)m (\d+)s$/, "已工作 $1 分 $2 秒"],
    [/^Worked for (\d+(?:\.\d+)?)s$/, "已工作 $1 秒"],
    [/^Worked for (.+)$/, "已工作 $1"], [/^(\d+) commands?$/, "$1 条命令"], [/^(\d+) failed$/, "$1 条失败"],
    [/^(\d+) stopped$/, "$1 条已停止"], [/^Ran (\d+) commands?$/, "运行了 $1 条命令"], [/^· (\d+) failed$/, "· $1 条失败"],
    [/^(\d+) files? changed$/, "$1 个文件有改动"], [/^(\d+) files?$/, "$1 个文件"],
    [/^Show (\d+) more$/, "再显示 $1 个"], [/^(\d+) sessions?$/, "$1 个会话"],
    [/^(\d+)m$/, "$1 分钟"], [/^(\d+)h$/, "$1 小时"],
    [/^(\d+)h (\d+)m$/, "$1 小时 $2 分"], [/^(\d+)m (\d+)s$/, "$1 分 $2 秒"], [/^(\d+(?:\.\d+)?)s$/, "$1 秒"],
    // Work-thread chrome: the running step's clock and the fixed step statuses (`app.js` tick/endTool/session history).
    [/^running · (\d+)h (\d+)m$/, "运行中 · $1 小时 $2 分"],
    [/^running · (\d+)m (\d+)s$/, "运行中 · $1 分 $2 秒"],
    [/^running · (\d+(?:\.\d+)?)s$/, "运行中 · $1 秒"],
    [/^stopped$/, "已停止"], [/^killed after ([\d.]+)s$/, "已终止 · $1 秒"],
    [/^exit (-?\d+) · ([\d.]+)s$/, "退出码 $1 · $2 秒"],
    [/^you ran this$/, "你运行的"], [/^you ran this · exit (-?\d+)$/, "你运行的 · 退出码 $1"],
  ];
  /* The text is looked up trimmed (a node's text usually has no padding, a composed phrase sometimes does), then
     the patterns get a second pass over the untrimmed text: a few spell out the whitespace around a phrase that is
     concatenated into a bigger string ("3 files · ", " since “x”"), which a trimmed key can never match. */
  const translate = (source: any) => {
    const text = String(source);
    const key = text.trim();
    if (zh[key]) return zh[key];
    const lower = zhLower.get(key.toLowerCase());
    if (lower) return lower;
    for (const [re, to] of patterns as any[]) if ((re as any).test(key)) return key.replace(re, to);
    for (const [re, to] of patterns as any[]) if ((re as any).test(text)) return text.replace(re, to);
    return null;
  };
  Object.assign(zh, { "No conversations yet": "还没有会话", "No sessions yet": "还没有会话", "High": "高",
    "Medium": "中", "Low": "低", "Minimal": "最低", "Max": "最高", "Extra high": "极高" });
  // What a walk through every page in Chinese still found in English: page bodies, tooltips, the pickers.
  Object.assign(zh, {
    "Context": "上下文", "Hide the sidebar": "隐藏侧栏", "Close the sidebar": "关闭侧栏",
    "Show the sidebar": "显示侧栏", "New conversation without a project": "新建不属于项目的会话",
    "Add a project": "添加项目", "Add a project: a folder to work in": "添加项目：选择一个工作文件夹",
    "Resize sessions sidebar": "调整侧栏宽度", "Resize details panel": "调整侧边面板宽度",
    "The branch the work is on": "当前工作所在的分支", "Send (Enter)": "发送（Enter）", "Stop (Esc)": "停止（Esc）",
    "Send to the model as it works (Enter)": "在模型工作时发送（Enter）",
    "The model works on this session elsewhere; send once it is done": "模型正在别处处理此会话，完成后再发送",
    "Search models, connections or sources": "搜索模型、连接或来源",
    "Mark as unread": "标为未读",
    "Pin to the top": "置顶", "Search models": "搜索模型", "Models": "模型", "Favorites": "收藏",
    "All models": "全部模型", "Loading models…": "正在加载模型…",
    "All connections": "所有连接", "Manage connections": "管理连接", "Set by the model": "由模型决定",
    "This connection lists no models.": "该连接没有提供模型列表。",
    "Add a key or sign in under Settings → Models.": "请前往 设置 → 模型 添加密钥或登录。",
    "This service does not list its models. Type a model's name to use it.":
      "该服务没有提供模型列表。输入模型名称即可使用。",
    "Kept in auth.json in FreeHand-rs's home, readable by your account only. A key is never shown again once saved.":
      "保存在 FreeHand-rs 主目录的 auth.json 中，仅你的系统账户可读。密钥保存后不会再次显示。",
    "Your ChatGPT plan": "你的 ChatGPT 订阅", "Continue with ChatGPT": "使用 ChatGPT 登录",
    "Add a key": "添加密钥", "Hide other providers": "收起其他服务商", "saved": "已保存",
    "The model's thinking": "模型的思考过程",
    "Shown as text, as one line each to open, or not at all": "以正文显示、折叠为可展开的标题，或完全不显示",
    "Text": "正文", "Hidden": "隐藏", "Conversation": "对话",
    "When a turn ends while you are elsewhere": "一轮结束而你不在此页面时",
    "A system notification": "发送一条系统通知", "Quiet": "静默", "Notify": "通知",
    ["Notifications are blocked for this page: allow them in the browser's settings for this site, then choose "
      + "Notify again."]: "此页面的通知已被阻止：请在浏览器的网站设置中允许通知，然后再次选择“通知”。",
    "This browser cannot show notifications.": "这个浏览器无法显示通知。",
    "Nothing spent in this period.": "这段时间没有花费。",
    "Open in editor": "在编辑器中打开",
    "Automatic compaction": "自动压缩", "Choose how FreeHand-rs looks and works.": "选择 FreeHand-rs 的外观与操作方式。",
    "Select a shortcut and press new keys. Esc cancels.": "选中一个快捷键后按下新的按键，Esc 取消。",
    "Terminal drawer": "终端抽屉", "Side panel": "侧边面板",
    ["Defaults for new conversations. Existing conversations keep their configuration. Keys stay in Account "
      + "settings or environment variables, never in the endpoint URL."]:
      "新会话的默认配置，已有会话保持各自的配置。密钥只保存在“账户”设置或环境变量中，不会写进服务地址。",
    ["A session is told their names; the model reaches them from bash with `freehand mcp`, and lists a server's "
      + "tools only when it wants them."]:
      "会话只会被告知这些服务的名称；模型在 bash 中通过 `freehand mcp` 访问它们，需要时才列出某个服务的工具。",
    ["Instructions you keep for particular kinds of task, one SKILL.md each. A session is told their names and "
      + "descriptions; the model reads one when the task matches."]:
      "为特定类型任务保存的指令，每个技能一份 SKILL.md。会话会被告知它们的名称和描述，任务匹配时模型才读取。",
    ["Install a local SKILL.md or paste text below. Review it before installing. Only user skills are editable "
      + "here. Project skills stay in their project. No installer is run."]:
      "安装本地的 SKILL.md，或在下方粘贴内容。安装前请先检查。这里只能编辑用户技能，项目技能留在各自的项目中，"
      + "不会运行任何安装程序。",
    ["Time filters include whole sessions last updated in the period, not exact invoice periods. Provider quota "
      + "is not exposed by all APIs; no balance is invented here."]:
      "时间筛选按会话最后更新时间归入整段会话，并非精确的账单周期。并非所有服务都提供额度信息，这里不会估造余额。",
    "Monthly budget (USD, informational; does not stop models)": "每月预算（美元，仅供参考，不会停止模型）",
    "No budget": "未设预算", "Estimated cost over time": "预估费用趋势",
    ["No project folders are persistent, not temporary. Forks can share one folder. Trash still owns its files; "
      + "only unreferenced workspaces can be cleaned."]:
      "无项目会话的文件夹是持久保存的，不是临时目录。分支会话可以共用同一个文件夹；废纸篓中的会话仍占有其文件，"
      + "只有不再被引用的工作空间才能清理。",
    ["Deleted conversations can be restored with their history, attachments and snapshots. Permanent deletion "
      + "does not delete their working files."]:
      "已删除的会话可以连同历史、附件和快照一起恢复。永久删除不会删除它们的工作文件。",
    ["The terminal has the same sessions: `freehand -c` continues the latest one here, `freehand --resume` "
      + "picks one."]: "终端里也是同一批会话：`freehand -c` 继续这里最近的一个，`freehand --resume` 可以挑选。",
    ["Start your dev server in Terminal, then connect here. This does not start commands or proxy credentials. "
      + "Only local servers are allowed."]:
      "先在终端启动开发服务器，再在这里连接。这里不会运行命令，也不会代理凭据，只允许本机服务。",
    "Side-by-side diff": "并排显示差异", "Wrap diff lines": "差异自动换行",
    "↑ ↓ to choose · Enter to open · Esc to close": "↑ ↓ 选择 · Enter 打开 · Esc 关闭",
    "Quick switcher results": "快速切换结果", "Clear": "清屏", "Send Ctrl-C": "发送 Ctrl-C",
    "Clear the screen": "清屏", "Hide the terminal": "隐藏终端", "Dismiss": "关闭提示",
    "Previous match": "上一个匹配", "Next match": "下一个匹配", "Sessions": "会话", "Suggestions": "建议",
    "Details": "详情", "Conversation turns": "会话轮次", "Conversation preview": "会话预览", "Undo": "撤销",
    "Only archived sessions": "只有已归档的会话", "Unarchive": "取消归档",
    "Archived": "已归档", "Unarchived": "已取消归档", "Pinned to the top": "已置顶", "Unpinned": "已取消置顶",
  });
  // the first things a new person meets: connecting a model, and whether a folder is trusted
  Object.assign(zh, {
    "FreeHand-rs talks to the model service you choose, with your own account or key.":
      "FreeHand-rs 直接连接你选择的模型服务，使用你自己的账户或密钥。",
    "Connect a model to send this. Your message stays here until you do.": "连接一个模型后才能发送，消息会一直留在这里。",
    "Use your ChatGPT plan": "使用你的 ChatGPT 订阅", "Paste an OpenAI API key": "粘贴 OpenAI API 密钥",
    "Billed to your API account": "按你的 API 账户计费", "Paste an Anthropic API key": "粘贴 Anthropic API 密钥",
    "Claude models": "Claude 系列模型", "Other providers": "其他服务商", "More services": "更多服务", "API key": "API 密钥",
    "Pick the service you have an account with.": "选择你已有账户的服务。",
    "FreeHand-rs talks to the service directly, with your own account or key.":
      "FreeHand-rs 直接连接服务，使用你自己的账户或密钥。",
    "DeepSeek, Gemini, Kimi…": "DeepSeek、Gemini、Kimi…",
    "Do you trust the files in this folder?": "你信任这个文件夹里的文件吗？",
    "Yes, I trust this folder": "是，我信任这个文件夹", "No": "否",
    "Its AGENTS.md and project skills are loaded": "会加载其中的 AGENTS.md 和项目技能",
    "Its AGENTS.md and project skills are left out": "不会加载其中的 AGENTS.md 和项目技能",
    ["Either way, commands run with your permissions: FreeHand-rs has no sandbox. Use a container for code you do not "
      + "trust."]: "无论如何选择，命令都以你的权限运行：FreeHand-rs 没有沙箱。不信任的代码请放在容器中运行。",
    "Delete this session?": "删除这个会话？", "A title for this session.": "为这个会话起个标题。",
  });
  patterns.push(
    [new RegExp("^(.+)\\nEither way, commands run with your permissions: FreeHand-rs has no sandbox\\. "
      + "Use a container for code you do not trust\\.$"),
     "$1\n无论如何选择，命令都以你的权限运行：FreeHand-rs 没有沙箱。不信任的代码请放在容器中运行。"],
    [new RegExp("^“(.+)”\\nIt is moved to the trash folder in FreeHand-rs's home, not erased\\. "
      + "The files it changed stay as they are\\.$"),
     "“$1”\n它会被移到 FreeHand-rs 主目录的废纸篓，而不是被抹除。它改动过的文件保持原样。"],
  );
  // what the foot of the page says after an action (said with a capital)
  Object.assign(zh, {
    "Archived: out of the list, and found by search": "已归档：不再显示在列表中，仍可通过搜索找到",
    "Back in the list": "已回到列表", "Pinned to the top of the list": "已置顶", "Restored": "已恢复",
    "Rewound": "已回退", "Nothing to revert": "没有可还原的改动", "Copy saved": "副本已保存",
    "Skill saved": "技能已保存", "Sent in place of the earlier message": "已替换之前的消息并发送",
    "This waits until the model is done": "请等模型完成当前工作", "Open a session to use this file.": "请先打开一个会话再使用此文件。",
    "Still stopping — try again in a moment": "仍在停止中，请稍后再试",
    "Wait for the attached files to finish reading": "请等待附件读取完成",
    "Some attachments could not be added. Remove or reattach the failed files before sending.":
      "部分附件添加失败。请先移除或重新添加失败的文件，再发送消息。",
    "Requires a local file path": "需要本地文件路径",
    "Paths inserted only — file contents are not attached": "仅插入了路径，文件内容没有作为附件",
    "This is the folder FreeHand-rs was opened in: it stays": "这是 FreeHand-rs 启动时所在的文件夹，会一直保留",
    "This session was deleted (moved to FreeHand-rs's trash folder)": "该会话已删除（已移入 FreeHand-rs 的废纸篓）",
    "The sign-in could not start": "无法开始登录",
    "Choose a unique modified shortcut. Editing and system shortcuts are reserved.":
      "请选择一个未被占用、带修饰键的快捷键。编辑类和系统快捷键已被保留。",
    "Native shortcut settings could not be updated.": "无法更新系统菜单中的快捷键。",
    "Worktree created. New conversations here have an isolated working folder.":
      "工作树已创建，在这里新建的会话会使用独立的工作文件夹。",
  });
  patterns.push(
    [/^(\d+) files? restored$/, "已恢复 $1 个文件"], [/^Reverted (\d+) files?$/, "已还原 $1 个文件"],
    [/^Delete “(.+)”\?$/, "删除“$1”？"], [/^Restore “(.+)”\?$/, "恢复“$1”？"], [/^Revert “(.+)”\?$/, "还原“$1”？"],
    [/^Reverted “(.+)”$/, "已还原“$1”"], [/^Deleted “(.+)”$/, "已删除“$1”"], [/^Restored “(.+)”$/, "已恢复“$1”"],
    [/^(\d+) files? put back$/, "已找回 $1 个文件的改动"],
    [/^The files could not be restored: Cannot restore (.+): a folder is in the way\. No files were changed\.$/,
      "无法还原“$1”：此路径已有文件夹。未改动任何文件。"],
    [/^Model: (.+), for this new session$/, "模型：$1，用于这个新会话"],
    [/^Model: (.+), from your next message$/, "模型：$1，从下一条消息起生效"],
    [/^“(.+)” is done$/, "“$1”已完成"],
    [/^Add to favorites \((.+)\)$/, "加入收藏（$1）"], [/^Remove from favorites \((.+)\)$/, "取消收藏（$1）"],
    [/^Hide the sidebar \((.+)\)$/, "隐藏侧栏（$1）"], [/^Show the sidebar \((.+)\)$/, "显示侧栏（$1）"],
    [/^Sessions, projects and actions \((.+)\)$/, "会话、项目与操作（$1）"],
    // by name: a session called "Rotate the API key" keeps its title
    [new RegExp("^((?:OpenAI|Anthropic|OpenRouter|Google Gemini|DeepSeek|Moonshot Kimi|Alibaba Qwen|Z\\.ai GLM"
      + "|Zhipu GLM|MiniMax|xAI|Groq|Mistral)(?: \\(CN\\))?) API key$"), "$1 API 密钥"],
    [/^More providers \((\d+)\)…$/, "更多服务商（$1）…"],
    [/^New sessions use the (.+) API at (.+)\.$/, "新会话使用 $1 接口，地址为 $2。"],
    [/^New sessions use the (.+) API\.$/, "新会话使用 $1 接口。"],
    [/^No file has changed since “(.+)”\.$/, "自“$1”以来没有文件改动。"],
    [/^\$([\d.,]+) estimated · (\d+) sessions?$/, "预估 $$$1 · $2 个会话"],
    [/^([\d,]+) input tokens · ([\d,]+) output tokens$/, "输入 $1 tokens · 输出 $2 tokens"],
    [/^(.+) in managed workspaces · (.+) disk space available$/, "托管工作空间占用 $1 · 磁盘可用 $2"],
  );
  // the settings window and the side panel, as redrawn: pages of grouped rows, a panel with tabs in its header
  Object.assign(zh, {
    "Shortcuts": "快捷键", "Advanced": "高级", "Tools": "工具", "Data": "数据",
    "Progress updates": "进度汇报",
    ["Restart the local service to use progress updates. Reloading the window only refreshes "
      + "the interface."]: "重启本地服务后即可使用进度汇报，仅重新加载窗口不会更新后端服务。",
    ["Restart the local service to use progress updates. Reloading the window only refreshes "
      + "the interface. Stop and restart freehand web, then reopen its address."]:
      "重启本地服务后即可使用进度汇报。请停止并重新启动 freehand web，然后打开新的地址；仅刷新页面不会更新后端。",
    "Restart required": "需要重启服务",
    "Progress updates saved": "进度汇报设置已保存",
    "Apply progress updates to": "进度汇报应用于",
    "Brief updates before tools, at key findings and when work goes quiet. On by default.":
      "在调用工具前、有重要发现或持续未汇报时简短更新。默认开启。",
    "Asked": "已提问", "Answered": "已回答", "Sent to the conversation": "已发送至对话",
    "Skip": "跳过", "Waiting for your answer": "等待你的回答", "Something else…": "其他回答…",
    "Questions for you": "待回答问题",
    "Type your answer…": "输入你的回答…", "Send answer": "发送回答", "Send answers": "发送回答",
    "Previous question": "上一题", "Go to next question": "下一题", "Next": "下一题", "Skip all": "全部跳过",
    "Hide question": "收起问题", "Waiting for your answer.": "正在等待你的回答。",
    "Still working. Answer when you can.": "任务仍在进行，随时可以回答。",
    "Answer to continue from here.": "回答后将继续此任务。",
    "Next question": "下一问建议", "Enable next-question suggestions?": "开启下一问建议？",
    "Enable suggestions": "开启建议", "Next-question suggestions saved": "下一问建议设置已保存",
    "Apply next-question suggestions to": "下一问建议应用于", "Suggested next message": "下一条消息建议",
    ["A suggested next message after a reply. Tab or → accepts; nothing is sent automatically. Off by default."]:
      "回复后显示一条下一问建议。按 Tab、→ 或点击采用，不会自动发送。默认关闭。",
    ["This may increase your costs. Each suggestion sends recent conversation text to this conversation's "
      + "model in a separate request, not included in its cost counter. Cancelling cannot undo tokens already "
      + "billed. Suggestions never send themselves."]:
      "这可能会增加您的费用。每条建议会通过独立请求，将近期对话文字发给当前会话所用的模型，"
      + "不计入会话内的费用统计。取消无法撤销已计费的 tokens。建议绝不会自动发送。",
    ["Restart the local service to use next-question suggestions. Reloading the window only refreshes "
      + "the interface."]: "重启本地服务后即可使用下一问建议，仅重新加载窗口不会更新后端服务。",
    ["Restart the local service to use next-question suggestions. Reloading the window only refreshes "
      + "the interface. Stop and restart freehand web, then reopen its address."]:
      "重启本地服务后即可使用下一问建议。请停止并重新启动 freehand web，然后打开新的地址；仅刷新页面不会更新后端。",
    "Applies after the current turn": "将在当前轮次结束后生效",
    "This conversation and new ones": "当前会话及新会话",
    "How conversations behave, and when FreeHand-rs asks for your attention.": "会话如何运作，以及 FreeHand-rs 何时提醒你。",
    "Theme, type and spacing. The theme follows you to every window.": "主题、文字与间距。主题会同步到每个窗口。",
    "Keys for what you do most. Choose one and press the new keys.": "常用操作的快捷键。点击后按下新的组合键。",
    "The services that run your models. Keys stay on this computer.": "运行模型的服务。密钥只保存在这台电脑上。",
    "What happens when a long conversation outgrows the model's context window.":
      "长对话超出模型上下文窗口时的处理方式。",
    "Tools from MCP servers. The model reaches them from bash with freehand mcp.":
      "来自 MCP 服务器的工具。模型通过 bash 中的 freehand mcp 使用它们。",
    "Instructions you keep for particular kinds of task, read by the model when one matches.":
      "为特定任务准备的说明，任务匹配时模型会读取。",
    "Shared personal skills (read-only)": "共享的个人技能（只读）",
    "What your conversations cost, estimated from the tokens they used.": "根据用量估算的会话花费。",
    "Folders FreeHand-rs made so a conversation could work apart from your checkout.":
      "FreeHand-rs 为会话单独创建的工作目录，与你的检出互不干扰。",
    "Deleted conversations, with their history, until you delete them for good.": "已删除的会话及其记录，直到你永久删除。",
    "Defaults for new conversations: protocol, endpoint and limits.": "新会话的默认设置：协议、地址与限制。",
    "The model new conversations use, and how FreeHand-rs reaches it. Open conversations keep theirs.":
      "新会话使用的模型，以及 FreeHand-rs 如何连接它。已打开的会话保持不变。",
    "Sign in or save a key once; every connection to that service uses it. Keys stay on this computer.":
      "登录或保存一次密钥，连接该服务的所有连接都会使用它。密钥保存在本机。",
    "Accounts and keys": "账户与密钥", "More providers": "更多服务商", "Fewer providers": "收起服务商",
    "New conversations": "新会话", "Service": "服务", "Change…": "更改…", "From environment": "来自环境变量",
    "Saved": "已保存", "Signed in": "已登录",
    "New conversations use": "新会话使用", "Default": "默认", "Make default": "设为默认",
    "Save and make default": "保存并设为默认", "Advanced…": "高级…", "Custom endpoint": "自定义地址",
    "Your gateway": "你的网关", "Protocol, endpoint and limits": "协议、地址与限制",
    "New conversations use this service": "新会话使用这个服务",
    "New conversations will use this service": "新会话将使用这个服务",
    "Remove the saved key?": "移除已保存的密钥？", "key removed": "密钥已移除",
    "Pick another service below with Make default. Conversations already open keep the one they started with.":
      "可在下方用“设为默认”换一个服务。已打开的会话继续使用它开始时的服务。",
    "Keys are kept in auth.json in FreeHand-rs's home, readable by your account only, and never shown again once saved.":
      "密钥保存在 FreeHand-rs 目录的 auth.json 中，仅你的账户可读，保存后不会再显示。",
    "As text, as a title you can open, or not at all":
      "显示为文字、可展开的标题，或不显示",
    "Open files in": "打开文件方式", "The editor that Open in editor uses": "“在编辑器中打开”使用的编辑器",
    "When a reply is ready": "回复完成时",
    "A notification, while you are in another window or conversation": "当你在其他窗口或会话中时发送通知",
    "Notify when a reply is ready": "回复完成时通知",
    ["Notifications are blocked for this page: allow them in the browser's settings for this site, then turn "
      + "this on again."]: "此页面的通知已被阻止：请在浏览器的站点设置中允许通知，然后再次开启。",
    "Servers": "服务器", "No MCP servers yet.": "还没有 MCP 服务器。",
    "How the model refers to it": "模型如何称呼它", "Command or address": "命令或地址",
    "What starts it, or its http(s) address": "启动它的命令，或它的 http(s) 地址", "Environment": "环境变量",
    "NAME=VALUE pairs (headers, for an address)": "NAME=VALUE 形式（地址则为请求头）", "Add server": "添加服务器",
    "Ask the server which tools it offers": "询问服务器提供哪些工具", "Asking…": "正在询问…",
    "It answers, and offers no tools.": "它有响应，但没有提供工具。",
    "From this project": "来自此项目", "Instructions for every conversation": "每个会话的说明",
    "Where things are": "文件位置",
    "The terminal has the same conversations: freehand -c continues the latest one here, freehand --resume picks one.":
      "终端里是同样的会话：freehand -c 继续最近的一个，freehand --resume 选择一个。",
    "No changes yet": "还没有改动", "Nothing changed": "没有改动", "Changes are not tracked here": "这里不跟踪改动",
    "Side by side": "左右对比", "Wrap long lines": "长行换行",
    "Its own folder": "独立目录", "Search projects": "搜索项目", "Choose a project": "选择项目",
    "No project matches": "没有匹配的项目", "New conversation here": "在这里新建会话",
    "Preview a local site": "预览本地网站", "Open a terminal": "打开终端",
    "Load again": "重新加载", "Open in your browser": "在浏览器中打开", "As wide as the panel": "与面板同宽",
    "As wide as a phone": "手机宽度", "Development server URL": "开发服务器地址",
    "Nothing to commit": "没有可提交的内容", "now": "刚刚", "Git actions": "Git 操作",
    "Close (Esc)": "关闭（Esc）", "Show": "显示", "Sort by": "排序",
    "View options and actions": "显示选项与操作", "Folder actions": "文件夹操作", "Filter this folder": "筛选当前文件夹",
    // Dynamic/status strings that stayed English in Chinese UI (F69).
    "Compacting context…": "正在压缩上下文…", "take back": "撤回", "Set by the model": "由模型设定",
    "Overwrites your changes": "会覆盖你的改动", "Keeps your changes": "保留你的改动",
    "Searching conversations…": "正在搜索会话…",
    "More rows available in the downloaded file.": "更多行可在下载的文件中查看。",
    "removed from the sidebar; its sessions are kept": "已从侧栏移除；其会话仍保留",
    "Rewind the conversation to before your last message and send it again": "回退对话到最后一条消息之前并重新发送",
  });
  patterns.push(
    [/^(\d+)% left$/, "剩余 $1%"], [/^Resets in (.+)$/, "$1 后重置"], [/^(\d+)h limit$/, "$1 小时限额"],
    [/^(\d+)-day limit$/, "$1 天限额"], [/^Weekly limit$/, "每周限额"],
    [/^(.+) · Through your gateway$/, "$1 · 通过你的网关"],
    [/^(.+) · The (.+) API, at (.+)$/, "$1 · $2 接口，地址 $3"],
    [/^(.+) · The (.+) API$/, "$1 · $2 接口"],
    [/^The (.+) API, through your gateway$/, "$1 接口，经由你的网关"], [/^The (.+) API, at (.+)$/, "$1 接口，地址 $2"],
    [/^The (.+) API$/, "$1 接口"], [/^New conversation in (.+)$/, "在 $1 中新建会话"],
    [/^Running: (\d+)$/, "运行中：$1"], [/^Needs review: (\d+)$/, "待查看：$1"],
    [/^(\d+) conversations? working$/, "$1 个会话正在运行"],
    [/^(\d+) conversations? finished since you last looked$/, "$1 个会话已完成，尚未查看"],
    // a picker group pick, with the connection's name and the model both captured
    [/^New conversations will use (.+) with (.+)$/, "新会话将使用 $1 的 $2"],
    [/^Saved (.+) as (.+)'s default; new conversations will use (.+)$/,
      "$1 已保存为 $2 的默认模型；新会话将使用 $3"],
    [/^New conversations will use (.+)$/, "新会话将使用 $1"], [/^Paste ([A-Z][A-Z0-9_]*)…$/, "粘贴 $1…"],
    [/^(.+) saved; new conversations will use it$/, "$1 已保存，新会话将使用它"],
    [/^Remove (.+)\?$/, "移除 $1？"], [/^(.+) removed$/, "已移除 $1"], [/^(.+) added$/, "已添加 $1"],
    [/^Put every file back as it was since “(.+)”$/, "把所有文件恢复到“$1”之前"],
    [/^No file has changed since “(.+)”\. What the model edits shows up here, to review before you keep it\.$/,
      "自“$1”以来没有文件改动。模型编辑的内容会显示在这里，供你检查后保留。"],
    [/^(.+), given to the model at the start of every conversation$/, "$1，在每个会话开始时交给模型"],
    [/^Not written yet\. Write (.+) and the model reads it at the start of every conversation\.$/,
      "尚未创建。写好 $1 后，模型会在每个会话开始时读取。"],
  );
  // Prompts and dialogs that were still English in Chinese mode.
  Object.assign(zh, {
    "The request failed.": "请求失败。",
    "Start without a project": "不选项目直接开始",
    "The model is done.": "模型已完成。",
    "Open one, then Unarchive it from its menu to list it again.": "打开会话后，可从菜单中取消归档，让它重新显示。",
    "FreeHand-rs's home, not erased. The files it changed stay as they are.": "FreeHand-rs 的主目录，并未删除；它改动的文件保持原样。",
    "Reading contents…": "正在读取内容…",
    "Could not read this image": "无法读取此图片",
    "Too many pixels · limit 40 MP": "像素过多 · 上限 40 MP",
    "Could not resize this image": "无法调整此图片大小",
    "Too large after resizing": "缩放后仍然太大",
    "This image could not be read back": "无法回读此图片",
    "Back into the input, before the model reads it": "放回输入框，在模型读取之前",
    "No file has changed": "没有文件改动",
    "What that turn changed": "该轮改动",
    "The model is told with your next message.": "模型会在你的下一条消息中得知。",
    "Undo these changes?": "撤销这些改动？",
    "Yes, restore these files": "是的，还原这些文件",
    "This waits until the model is done.": "需要等模型完成当前任务。",
    "There is no such message to go back to.": "没有可回退到的消息。",
    "Put them back": "放回原处",
    "The model": "模型",
    "The model's context": "模型上下文",
    "A folder on this machine to work in, as a path.": "本机上的工作文件夹路径。",
    "Skill files are limited to 1 MB.": "技能文件上限 1 MB。",
    "Replace skill?": "替换技能？",
    "Remove skill?": "移除技能？",
    "Restart local service?": "重启本地服务？",
    "Reset invalid configuration?": "重置无效配置？",
    "The original file is backed up, never discarded.": "原文件会被备份，不会丢弃。",
    "Back up & reset": "备份并重置",
    "Merge into the main folder…": "合并到主文件夹…",
    "Attached image": "附加的图片",
    "Wrap lines": "自动换行",
    "Copy code": "复制代码",
    "Binary file": "二进制文件",
    "Revert": "还原",
    "Restart": "重启",
    "New conversations can discover these instructions.": "新会话可以发现这些指令。",
    "Running agent tasks block restart. Local terminals will be closed. Conversations and saved drafts are kept.": "运行中的任务会阻止重启。本地终端将关闭，会话与已保存的草稿会保留。",
    "No file has changed in that turn.": "那一轮没有文件改动。",
    "Write a command after ! to run it in your shell (!! keeps its output from the model).": "在 ! 后输入命令即可在你的 shell 中运行（!! 不把输出交给模型）。",
    "That session is not here: deleted, or from another machine.": "该会话不在这里：可能已删除，或来自另一台机器。",
    "Project ready. Start a new conversation there; the original conversation history is preserved.": "项目已就绪。可在其中新建会话；原会话历史会保留。",
    "Resolve conflicting files in your editor, then stage.": "请在编辑器中解决冲突文件，然后暂存。",
    "Git uses its own credentials. Do not put passwords in remote URLs.": "Git 使用它自己的凭据。不要在远程 URL 中写入密码。",
    "Thinking": "思考", "You": "你",
  });
  patterns.push(
    [new RegExp("^The files go back to how they were before “(.+)”\\. The model is told with your next message\\.$"),
      "文件将还原到“$1”之前的状态。模型会在你的下一条消息中得知。"],
    [new RegExp("^No file has changed (.+)\\. What the model edits shows up here, to review before you keep it\\.$"),
      "自 $1 以来没有文件改动。模型编辑的内容会显示在这里，供你在保留前审阅。"],
    [new RegExp("^Merge (.+) into (.+)\\?$"), "把 $1 合并到 $2？"],
    [new RegExp("^Push goes to (.+)\\.$"), "推送到 $1。"],
    [new RegExp("^Backup: (.+)$"), "备份：$1"],
  );
  // Interface prompts that were still English in Chinese mode (audit 2026-12-23). Keep keys as the English text
  // the page renders; dynamic messages with a name or count are patterns below.
  Object.assign(zh, {
    // app.js: connection, errors, endings, tool chrome and shortcut help
    "FreeHand-rs's server cannot be reached. Is `freehand web` still running? What you typed is kept.":
      "无法连接 FreeHand-rs 服务。`freehand web` 还在运行吗？你输入的内容已保留。",
    "This page is from a server that has since restarted. Open the address `freehand web` printed (running it again prints it); what you typed is kept.":
      "此页面来自一个已经重启过的服务。请打开 `freehand web` 打印的地址（重新运行会再次打印）；你输入的内容已保留。",
    "This conversation has no asset ticket; reopen it.": "此会话没有资源票据，请重新打开。",
    "This page is from a server that does not issue session tickets; reload it.":
      "此页面来自不支持会话票据的服务，请重新加载。",
    "diagnostics copied": "诊断信息已复制",
    "New content · Back to latest ↓": "有新内容 · 回到最新 ↓",
    "Bash command": "Bash 命令", "Command output": "命令输出", "(no output)": "（无输出）",
    "Work details": "工作详情", "File actions": "文件操作", "No matches": "没有匹配结果",
    "Limit": "上限",
    "The provider's safety classifier stopped this response; nothing from it was kept.":
      "服务提供方的安全分类器拦截了此回复，其中内容均未保留。",
    "The conversation no longer fits the model's context window.": "对话已超出模型的上下文窗口。",
    "Usage limit reached.": "已达到用量上限。",
    "Stopped at the limit of model calls for one turn.": "已达单轮模型调用次数上限，已停止。",
    "Stopped at this session's cost limit.": "已达此会话的费用上限，已停止。",
    "The model is editing its context": "模型正在编辑其上下文",
    "You edited the context": "你编辑了上下文", "The model edited its context": "模型编辑了其上下文",
    "another FreeHand-rs window or terminal": "另一个 FreeHand-rs 窗口或终端",
    "Stopped mid-reply: the model has what it wrote so far.": "回复中途停止：模型已获得目前写出的内容。",
    "Stopped mid-reply: the model does not keep this part, and it is gone on a reload.":
      "回复中途停止：模型不会保留这部分内容，刷新后即消失。",
    "The turn failed.": "本轮失败。",
    "The service this conversation uses": "此会话使用的服务",
    "Set when the model is done, for your next message": "模型完成后设置，用于你的下一条消息",
    "For the session your message starts": "用于你消息开启的会话",
    "Eight images at most": "最多八张图片", "Not a text file": "不是文本文件", "Could not read this file": "无法读取此文件",
    "reply copied": "回复已复制", "path copied": "路径已复制", "code copied": "代码已复制",
    "working directory copied": "工作目录已复制", "Unwrap lines": "取消折行",
    "Keys and commands": "按键与命令", "send; while working, steer": "发送；模型工作时则引导",
    "queue until the current turn finishes": "排队，等到当前回合结束", "a new line": "换行",
    "what you sent before": "你之前发送过的内容", "stop the model; close a menu or panel": "停止模型；关闭菜单或面板",
    "show or hide the sidebar": "显示或隐藏侧栏", "this list": "此列表", "rename this session": "重命名此会话",
    "run in your own shell and share it": "在你自己的 shell 中运行并共享", "run without sharing": "运行但不共享",
    "mention a file": "提及文件", "there is no session yet": "还没有会话",
    "The model sees this with your next message": "模型会在你的下一条消息中看到此内容",
    "Not shared with the model": "未与模型共享",
    "since your last message": "自你上一条消息以来", "Revert anyway": "仍然还原",
    "Commands": "命令", "Output": "输出", "Notes": "备注",
    "Stop and restart freehand web, then reopen its address.": "请停止并重新启动 freehand web，然后重新打开其地址。",
    "This may increase your costs. Each suggestion sends recent conversation text to this conversation's model in a separate request, not included in its cost counter. Cancelling cannot undo tokens already billed. Suggestions never send themselves.":
      "这可能会增加你的费用。每次建议都会把最近的对话文本放在单独的请求中发送给此会话的模型，不计入其费用统计。取消无法撤销已经计费的 token。建议不会自动发送。",
    // / commands
    "start a new session in this folder": "在此文件夹中新建会话", "switch the model": "切换模型",
    "what the files changed since your last message": "自你上一条消息以来的文件改动",
    "put the files back as they were before your last message": "把所有文件还原到你上一条消息之前的状态",
    "go back to before one of your messages": "回退到你某条消息之前", "give this session a title": "为当前会话起标题",
    "save this session as a web page": "将此会话保存为网页", "copy the model's last reply": "复制模型的最后一条回复",
    "pin this session to the top of its project, or unpin it": "将此会话置顶到项目顶部，或取消置顶",
    "archive this session (search still finds it)": "归档此会话（仍可搜索到）",
    "the skills a session here is told about": "此目录会话可用的技能",
    "sign in, or add an API key": "登录或添加 API 密钥", "theme, notifications and the rest": "主题、通知及其他设置",
    // sessions-panel.js
    "Something went wrong.": "出了点问题。", "draft in its input": "输入框中有草稿",
    "(this folder is gone)": "（此文件夹已不存在）", "Project menu": "项目菜单",
    "No session matches.": "没有匹配的会话。", "Searching…": "正在搜索…",
    // state.js: draft sync and recovery
    "Desktop recovery backup could not be saved. Check disk space.": "无法保存桌面恢复备份，请检查磁盘空间。",
    "Draft storage unavailable": "草稿存储不可用",
    // workbench.js: settings, connections, Git and worktree dialogs
    "Connection check timed out. Try again later.": "连接检查超时，请稍后再试。",
    "Absolute destination path, including the new name. Existing files are never overwritten.":
      "目标绝对路径，需包含新名称。绝不覆盖已有文件。",
    "Unknown model": "未知模型", "Move to project": "移动到项目",
    "Choose a new absolute project folder. Files will be copied or moved there. You will choose how to preserve the original files next.":
      "选择一个新的项目文件夹绝对路径。文件将被复制或移动过去。接下来你会选择如何保留原文件。",
    "Copy or move working files?": "复制还是移动工作文件？",
    "The original conversation and its context stay in place. Moving leaves its working folder empty and old file links may no longer work.":
      "原会话及其上下文留在原处。移动后原工作文件夹会变空，旧文件链接可能失效。",
    "Shared workspaces can only be copied.": "共享工作空间只能复制。",
    "Copy (keep original)": "复制（保留原文件）", "Move files": "移动文件",
    "Use this branch's configured remote? Git credentials and hooks are used.": "使用此分支已配置的远程仓库？将使用 Git 凭据和钩子。",
    "Pull is fast-forward only; push never force-pushes.": "拉取仅限快进；推送从不强制推送。",
    "Set upstream": "设置上游分支", "Remote name for this branch": "此分支的远程仓库名称",
    "Select files first.": "请先选择文件。", "Discard unstaged changes?": "丢弃未暂存的改动？", "Discard": "丢弃",
    "Commit staged files?": "提交已暂存的文件？",
    "Git hooks and signing run as configured. Only the index is committed.": "Git 钩子与签名按配置执行。仅提交暂存区内容。",
    "Delete branch?": "删除分支？", "Only merged branches can be deleted here. Worktrees are kept.": "此处只能删除已合并的分支。工作树会保留。",
    "Merge": "合并", "Commit": "提交", "New branch": "新建分支", "Branch name": "分支名称", "Local branches and commits are kept.": "本地分支与提交会保留。",
    "Remote name": "远程仓库名称", "For example: origin": "例如：origin", "Remote URL": "远程仓库 URL",
    "HTTPS or git@host:repository; no embedded passwords.": "HTTPS 或 git@host:repository；不要把密码写进 URL。",
    "Parallel conversations sharing a folder can overlap. A worktree isolates files and the Git index while sharing repository history.":
      "共享同一文件夹的并行会话可能互相干扰。工作树能隔离文件与 Git 索引，同时共享仓库历史。",
    "Detached HEAD": "游离 HEAD", "Only a clean worktree without active conversations can be removed.": "只能移除没有活动会话且干净的工作树。",
    "Git refuses dirty trees. The branch and history are kept.": "Git 拒绝移除有未提交改动的工作树。分支与历史会保留。",
    "New worktree": "新建工作树", "New branch name. The folder is managed under FreeHand-rs/worktrees.": "新分支名称。文件夹由 FreeHand-rs/worktrees 管理。",
    "Use a different local development port, not FreeHand-rs's own service. Example: http://localhost:3000":
      "请使用其他本地开发端口，不要使用 FreeHand-rs 自己的服务。例如：http://localhost:3000",
    "Override service_tier": "覆盖 service_tier", "Custom": "自定义",
    // index.html
    "Insert into the running reply": "插入到运行中的回复",
  });
  patterns.push(
    // app.js: dynamic notices, toasts and aria labels
    [/^The server answered (.+)\.$/, "服务器返回了 $1。"],
    [/^Unexpected interface error: (.+)$/, "界面意外错误：$1"],
    [/^Unexpected error: (.+)$/, "意外错误：$1"],
    [/^The model looked at (.+)$/, "模型查看了 $1"],
    [/^Not sent: (.+?) · back in the input$/, "未发送：$1 · 已放回输入框"],
    [/^Not sent: (.+)$/, "未发送：$1"],
    [/^(.+) · (.+) characters, sent with the message$/, "$1 · $2 个字符，随消息发送"],
    [/^Remove the image (.+)$/, "移除图片 $1"],
    [/^(.+): only images and text files go with a message here\. Put it in the project and mention it with @, or attach it as a local file in the desktop app$/,
      "$1：这里只能随消息发送图片和文本文件。请把它放进项目并用 @ 提及，或在桌面版中将其作为本地文件添加。"],
    [/^Too large · limit (.+)$/, "过大 · 上限 $1"],
    [/^(.+) \(sent to the model\)$/, "$1（发送给模型）"],
    [/^model: (.+), for this new session · reasoning effort (.+) → (.+) \((.+) takes (.+)\)$/,
      "模型：$1，用于这个新会话 · 推理强度 $2 → $3（$4 支持 $5）"],
    [/^model: (.+), for this new session$/, "模型：$1，用于这个新会话"],
    [/^model: (.+), from your next message · reasoning effort (.+) → (.+) \((.+) takes (.+)\)$/,
      "模型：$1，从下一条消息开始生效 · 推理强度 $2 → $3（$4 支持 $5）"],
    [/^model: (.+), from your next message$/, "模型：$1，从下一条消息开始生效"],
    [/^model: (.+)$/, "模型：$1"],
    [/^The reasoning effort of (.+) is set by the model$/, "$1 的推理强度由模型决定"],
    [/^Revert (.+)\?$/, "还原 $1？"],
    [/^Back as (?:it was|they were) since your last message\. The other files keep their changes; the model is told with your next message\.$/,
      "回到你上一条消息之前的状态。其他文件保留其改动；模型会在你的下一条消息中得知。"],
    [/^Back as (?:it was|they were) since “(.+)”\. The other files keep their changes; the model is told with your next message\.$/,
      "回到“$1”之前的状态。其他文件保留其改动；模型会在你的下一条消息中得知。"],
    [/^Put every file back as it was since your last message$/, "把所有文件还原到你上一条消息之前的状态"],
    [/^Put every file back as it was since “(.+)”$/, "把所有文件还原到“$1”之前的状态"],
    [/^(.+) also changed after the agent edited (?:it|them), in the same places\. Reverting replaces those changes; you can put them back afterwards\.$/,
      "$1 也在智能体编辑后于相同位置发生了改动。还原会替换这些改动；之后你可以把它们放回去。"],
    [/^rewound; your changes to (.+) were replaced$/, "已回退；你对 $1 的改动已被替换"],
    [/^(\d+) files? put back$/, "$1 个文件已放回"],
    [/^(\d+) items?, about (.+) tokens of (.+)\. This is the transcript the model reads on every step and edits itself: when something is no longer needed, it cuts it out\. Nothing here changes it\.$/,
      "$1 项，约 $2 个 token（上下文共 $3）。这是模型每一步都会读取并自行编辑的上下文记录：当某些内容不再需要时，它会将其删去。这里的任何内容都不会改变它。"],
    [/^(\d+) items?, about (.+) tokens\. This is the transcript the model reads on every step and edits itself: when something is no longer needed, it cuts it out\. Nothing here changes it\.$/,
      "$1 项，约 $2 个 token。这是模型每一步都会读取并自行编辑的上下文记录：当某些内容不再需要时，它会将其删去。这里的任何内容都不会改变它。"],
    [/^There is a server named (.+) already\. Replace it\?$/, "已存在名为 $1 的服务器。要替换它吗？"],
    [/^Running (.+) in your shell · Esc stops it$/, "正在你的 shell 中运行 $1 · Esc 停止"],
    [/^Shared with the model: (.+)$/, "已与模型共享：$1"],
    [/^(.+) of (.+) tokens in context$/, "上下文 $1 / $2 个 token"],
    // sessions-panel.js
    [/^Menu of (.+)$/, "$1 的菜单"],
    [/^(\d+ conversations?) working$/, "$1 正在处理中"],
    [/^(\d+ conversations?) finished since you last looked$/, "自你上次查看后已有 $1 完成"],
    [/^Only archived conversations$/, "仅显示已归档会话"], [/^Only archived sessions$/, "仅显示已归档会话"],
    [/^Archived sessions \((.+)\)…$/, "已归档会话（$1）…"],
    [/^Archived in (.+)$/, "归档于 $1"],
    [/^Show (\d+) more projects?$/, "再显示 $1 个项目"],
    // state.js: draft sync failure (the local service did not answer the save in time)
    [/^Changes have not synced to the local service: the local service did not respond\. Retrying automatically; keep this window open or export your draft\.$/,
      "改动尚未同步到本地服务：本地服务没有响应。正在自动重试；请保持此窗口打开或导出草稿。"],
    [/^Changes have not synced to the local service: (.+)\. Retrying automatically; keep this window open or export your draft\.$/,
      "改动尚未同步到本地服务：$1。正在自动重试；请保持此窗口打开或导出草稿。"],
    // workbench.js
    [/^More for (.+)$/, "$1 的更多操作"], [/^Override (.+)$/, "覆盖 $1"],
  );
  Object.assign(zh, {
    "The unsent message was kept in its original conversation's draft.": "未发送的消息已保留在原会话的草稿中。",
  });
  patterns.push(
    [/^(.+) is not a command here \((.+)\?\)\. Type \/ to see them; start with a space to send it to the model as it is\.$/,
      "$1 在这里不是命令（你要找的是 $2？）。输入 / 查看可用命令；以空格开头可直接把内容原样发送给模型。"],
    [/^(.+) is not a command here\. Type \/ to see them; start with a space to send it to the model as it is\.$/,
      "$1 在这里不是命令。输入 / 查看可用命令；以空格开头可直接把内容原样发送给模型。"],
    [/^(\d+) turns · (\d+)–(\d+) of (\d+)$/, "$1 个回合 · 第 $2–$3 个，共 $4 个"],
    [/^Turn (\d+): (.+)$/, "第 $1 回合：$2"],
    [/^Use “(.+)”$/, "使用“$1”"], [/^Close (.+)$/, "关闭 $1"], [/^Contents · (.+)$/, "内容 · $1"],
    [/^Remove (.+)$/, "移除 $1"], [/^Select (.+)$/, "选择 $1"],
  );
  patterns.push(
    [/^“(.+)”\nIt is moved to the trash folder in FreeHand-rs's home, not erased\. The files it changed stay as they are\.$/,
      "“$1”\n它会被移到 FreeHand-rs 主目录下的废纸篓，并未真正删除。它改动过的文件保持原样。"],
    [/^Running: (d+)$/, "运行中：$1"], [/^Needs review: (d+)$/, "待查看：$1"],
    // 0.2.0: the sidebar's own pages ("View all conversations" / "View all sessions" / "View all projects" are in
    // the dictionary above; the button builds the label from its kind) and the model moved between connections.
    [/^View all (.+)$/, "查看全部 $1"],
    [/^(.+) on (.+), from the next turn$/, "$1 · $2，从下一轮起生效"],
    [/^This conversation now uses (.+) on (.+)$/, "此会话现在使用 $1（连接：$2）"],
  );
  const zhLower = new Map(Object.keys(zh).map((k) => [k.toLowerCase(), zh[k]]));
  // Chinese → the English it translates, for text the page itself wrote in Chinese (`tr("…", "…")` in workbench.ts
  // and panels.ts). Every node the page draws that way is remembered by its English source, so switching back to
  // English puts the English back instead of leaving Chinese in the open dialog or drawer (Web 前端审查 4).
  const zhReverse = new Map();
  for (const [en, cn] of Object.entries(zh)) {
    if (typeof cn === "string" && !zhReverse.has(cn)) zhReverse.set(cn, en);
  }
  const reverseSource = (value: any) => {
    const key = String(value).trim();
    if (!key) return null;
    return zhReverse.get(key) || null;
  };
  const originals = new WeakMap();
  let language = "en", timer: any = 0;
  // While a reply is being written in (app.ts sets <html data-streaming="1">), the observer only notes that
  // something changed and looks again shortly; the whole page is walked once the stream has stopped, instead of
  // once per streamed frame (Web 前端审查 2). A language switch still translates at once (freehandLanguage).
  const streaming = () => {
    const root = document.documentElement;
    return typeof root.getAttribute === "function" && root.getAttribute("data-streaming") === "1";
  };
  const IDLE_MS = 140;
  // the conversation itself is never translated, only the chrome around it (the welcome page, the folded work's
  // summaries, the footers of replies)
  // Steps carry model-written titles and command text (`.cmd`), which are never translated; their `.status` is UI
  // chrome (`running · 59s`, `0.3s`, `stopped`, `exit 1 · 0.2s`) and is translated through the root below.
  // User- and model-authored strings (session titles, project/folder names, file names, commands) must never be
  // rewritten by the dictionary (F64); only the page chrome around them is translated.
  const excluded = "#log .say,#log .you,#log .step .cmd,code,pre,.math,textarea,.file-name,.commit-row,"
    + ".palette-option,#title,.terminal-screen,.d-body,.diagnostic,.model-status,#next-question-text,.raw,"
    + ".row .name,.proj-head .name,.name,.row .meta,.pop .sub,.welcome b,#crumb,.file-card-name,.sent-file-name";
  const roots = "#side,#head,#drawer,#dialog,dialog,.pop,#findbar,#dock,#notice,#toasts,.termdock,#log .welcome,"
    + "#log details.work > summary,#log .turn > summary,#log .retry-status,#log .transport-warning,"
    + "#log .foot,#log .ctx,#log .tag,#log .chip,#log .note,#log .step > summary > .status,#latest";
  const pending = new Set<any>();
  function update(regions: any) {
    for (const root of regions) {
      if (!root.isConnected) continue;
      // A closed drawer keeps its previews mounted. Opening it updates the header and schedules another pass.
      if (root.id === "drawer" && root.hidden) continue;
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      while (walker.nextNode()) {
        const node = walker.currentNode;
        if (node.parentElement?.closest(excluded)) continue;
        let source = originals.has(node) ? originals.get(node) : node.nodeValue;
        if (!originals.has(node) && !translate(source)) {
          // a Chinese string the page itself wrote (`tr("…", "…")`): its English source is what it is remembered by
          const english = reverseSource(source);
          if (english !== null) source = english;
        }
        const before = translate(source);
        if (node.nodeValue !== source && node.nodeValue !== before) {
          const english = reverseSource(node.nodeValue);
          source = english !== null ? english : node.nodeValue;
        }
        const translated = translate(source);
        if (!translated) continue;
        originals.set(node, source);
        const value = language === "zh" ? translated : source;
        if (node.nodeValue !== value) node.nodeValue = value;
      }
      for (const node of root.querySelectorAll("[placeholder],[aria-label],[title]")) {
        if (node.closest(excluded)) continue;
        for (const key of ["placeholder", "aria-label", "title"]) {
          const originalKey = "data-i18n-" + key;
          const now = node.getAttribute(key);
          let original = node.getAttribute(originalKey) || now;
          if (original !== null && !translate(original)) {
            const english = reverseSource(original);
            if (english !== null) original = english;
          }
          // set anew by the page since (a tooltip that says what is current): that is the original now
          if (now !== null && now !== original && now !== translate(original)) {
            const english = reverseSource(now);
            original = english !== null ? english : now;
          }
          // a tooltip with a key in it ("Hide the sidebar (⌘B)") is found by pattern, as text is
          const to = original === null ? null : translate(original);
          if (!to) { if (node.hasAttribute(originalKey)) node.removeAttribute(originalKey); continue; }
          if (node.getAttribute(originalKey) !== original) node.setAttribute(originalKey, original as any);
          const next = language === "zh" ? to : original;
          if (node.getAttribute(key) !== next) node.setAttribute(key, next as string);
        }
      }
    }
    // Our own text and tooltip writes don't need another frame.
    observer.takeRecords();
    pending.clear();
  }
  // Mutations are collected and the page is walked after a short quiet period, not once per streamed frame.
  const later = () => {
    timer = setTimeout(() => {
      timer = 0;
      if (streaming()) { later(); return; }
      update(pending);
    }, IDLE_MS);
  };
  const observer = new MutationObserver((changes: any) => {
    for (const { target, addedNodes } of changes) {
      const parent = target.nodeType === Node.TEXT_NODE ? target.parentElement : target;
      const root = parent?.closest?.(roots);
      if (root) { pending.add(root); continue; }
      // A turn can arrive with its summary and footer already inside it.
      for (const node of addedNodes) {
        if (node.nodeType !== Node.ELEMENT_NODE) continue;
        if (node.matches(roots)) pending.add(node);
        for (const child of node.querySelectorAll(roots)) pending.add(child);
      }
    }
    if (pending.size && !timer) later();
  });
  // Attribute changes too: when the page restores an English placeholder after a suggestion or a session
  // switch, the dictionary brings it back to the chosen language (F68).
  observer.observe(document.body, {
    childList: true,
    subtree: true,
    characterData: true,
    attributes: true,
    attributeFilter: ["placeholder", "title", "aria-label"],
  });
  window.freehandLanguage = (value: any) => {
    language = value;
    document.documentElement.lang = value === "zh" ? "zh-CN" : "en";
    update(document.querySelectorAll(roots));
  };
})();
