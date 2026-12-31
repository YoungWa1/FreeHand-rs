# 发布脚本本地测试（tools/release-tests）

不需要真实 GitHub、真实证书或外网：测试在临时目录创建最小 git 仓库与假产物，用本地 mock GitHub API 实际运行
`tools/release.ps1`、`tools/package-source.ps1` 与 `desktop/scripts/package-exe.ps1` 的相关路径。

## 运行

```powershell
node --test tools\release-tests\release-flow.test.mjs
# 或（Node 22+ 支持带引号的 glob；直接传目录会被当作模块路径）
node --test "tools\release-tests\*.test.mjs"
```

## 文件

- `mock-github-server.mjs`：本地 mock GitHub Releases API（只监听 `127.0.0.1`，无外网请求）。
  覆盖 `GET /repos/:owner/:repo/releases/tags/:tag`、`POST /repos/:owner/:repo/releases`（强制 `draft=true`）、
  `PATCH /repos/:owner/:repo/releases/:id`、`POST /uploads/.../assets?name=`（`upload_url` 返回的地址）、
  `GET /repos/:owner/:repo/releases/assets/:id`（回读 size/digest）。
  也可单独启动：

  ```powershell
  $env:GITHUB_TOKEN = 'test-token'
  node tools\release-tests\mock-github-server.mjs   # 打印 http://127.0.0.1:<port>
  # 可选环境变量：MOCK_EXISTING=1、MOCK_CORRUPT_ASSET=<资产名>、MOCK_CORRUPT_MODE=digest|size、MOCK_TOKEN=<token>
  curl http://127.0.0.1:<port>/__state
  ```

- `release-flow.test.mjs`：`node:test` 测试，覆盖：
  1. `package-source.ps1 -Commit HEAD` 取自已提交树（排除脏工作树/未跟踪文件）；默认模式保持工作树兼容；
  2. `release.ps1 -ApiBase http://127.0.0.1:<port> ...`：先建 draft → 上传 → 回读 size/digest 校验 → 全部通过才 PATCH `draft=false`；
  3. 已存在 Release 拒绝且不创建/上传；
  4. 上传回读 digest / size 不一致时失败并保持 draft（不发 PATCH）；
  5. `FREEHAND_UPDATE_SIGN_KEY` 生成并上传 `update-manifest.json` + `.sig`（ed25519 验签通过）；未设置且无 `-AllowUnsigned` 时在 API 前拒绝；
  6. `-SkipBuild` 仍执行 `Assert-VersionConsistency`，并校验复用的源码 zip 文件清单与 HEAD 一致；
  7. `-DryRun` 准确报告更新清单签名与 Authenticode 签名状态且不发网络请求；
  8. 正常流程（临时 bare remote）：`package-exe`（签名参数透传）→ 提交/推送 → 基于 HEAD 生成源码 zip → 上传；
  9. `package-exe.ps1` 的 Authenticode 参数校验 / `SIGNTOOL` 解析；并用假 `signtool`（+ 本机存在 `makensis` 时）实测
     依次签名暂存 `freehand-rs.exe`/`freehand-copilot-bridge.exe`/`freehand-desktop.exe`、再签安装包，且 `version.json` 记录签名后的 SHA256/大小；
  10. **R7-06 质量闸门**：正式模式（非 `-DryRun`）传 `-SkipTests`/`-SkipBuild` 而未加 `-AllowSkipGate` 时在构建/网络前拒绝；
      `-AllowSkipGate` 缺少非空 `-Reason` 同样拒绝；显式豁免时把原因写入控制台日志、`GITHUB_STEP_SUMMARY`、Release body
      与 `dist/release-gate.json`；`-DryRun` 保持无副作用并提示正式发布会被拒绝。

> 本测试已接入 `.github/workflows/ci.yml` 的 `tools`（windows-latest）与 `release-preflight` job。

## 非本地可验证项

- 真实代码签名证书（PFX/证书存储）与真实 `signtool.exe` 加 RFC3161 时间戳；
- 真实 GitHub API（`https://api.github.com` / `https://uploads.github.com`）与真实凭据；
- 真实 Rust/Electron 构建产物与 NSIS 完整安装器（测试只用最小 NSIS 脚本与假可执行文件验证顺序）。
