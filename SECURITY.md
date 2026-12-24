# 安全政策

## 报告漏洞

请不要在公开 issue 中披露未修复的漏洞细节。请通过 GitHub 的 **Security Advisory**（仓库 Security 页）私下报告，并附上复现步骤、影响版本与最小样例。维护者在确认后会在合理时间内回复并协调修复与披露。

## 安全模型与已知边界

面向用户的安全模型与边界详见 [`docs/26-security.md`](docs/26-security.md)。要点：

- FreeHand 以你的本机权限运行，**没有系统级沙箱**；请不要用它处理不可信代码（使用容器/虚拟机）。
- 审批门（危险命令拒绝/询问，默认桌面 `deny`）是**安全护栏，不是沙箱**；规则可被绕过的可能性不承诺为零。
- 默认配置与凭据存储：Windows 上 `auth.json` 默认明文，可用 `FREEHAND_ENCRYPT_AUTH=1` 启用 DPAPI 信封；模型 bash 工具默认继承环境变量（可用 `shell_environment_policy` 排除）。
- 安装包未做 Authenticode 签名；无签名更新不会自动下载/安装，只在手动检查更新并确认“安装未签名更新”后按 Release 资产 SHA-256 校验安装。

## 支持版本

当前维护最新 `0.1.6.x` 发布线。
