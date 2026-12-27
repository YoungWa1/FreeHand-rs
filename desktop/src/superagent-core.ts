// SuperAgent 桌面入口的纯逻辑（不依赖 Electron，便于 Node 测试）：
// 状态目录、面板地址文件解析、带令牌与展示地址、status --json 输出解析、面板可达性检查与守护进程控制。

import { spawn } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

/// 覆盖状态目录的环境变量名（与 freehand-rs superagent 的默认规则一致）。
export const STATE_DIR_ENV = "FREEHAND_SUPERAGENT_STATE_DIR";

/// SuperAgent 状态目录：环境变量优先，否则是用户主目录下的 .freehand-superagent。
export function stateDir(env: NodeJS.ProcessEnv = process.env, homeDir: string = os.homedir()): string {
  const configured = String(env[STATE_DIR_ENV] || "").trim();
  return configured || path.join(homeDir, ".freehand-superagent");
}

export interface PanelState {
  url: string;
  token: string;
  pid: number;
}

/// 解析 web.json：必须是回环 http 地址，且带非空令牌。
export function parsePanelState(text: string): PanelState | null {
  try {
    const value = JSON.parse(text) as Record<string, unknown>;
    const url = typeof value.url === "string" ? value.url.trim() : "";
    const token = typeof value.token === "string" ? value.token.trim() : "";
    const pid = typeof value.pid === "number" && Number.isFinite(value.pid) ? value.pid : 0;
    if (!url || !token) return null;
    const parsed = new URL(url);
    if (parsed.protocol !== "http:") return null;
    if (parsed.hostname !== "127.0.0.1" && parsed.hostname !== "localhost") return null;
    return { url: `${parsed.origin}${parsed.pathname}${parsed.search}`, token, pid };
  } catch {
    return null;
  }
}

export function readPanelState(directory: string): PanelState | null {
  try {
    return parsePanelState(fs.readFileSync(path.join(directory, "web.json"), "utf8"));
  } catch {
    return null;
  }
}

/// 面板地址（带一次性令牌）：打开的窗口使用这个地址。
export function panelUrl(state: PanelState): string {
  const parsed = new URL(state.url);
  parsed.searchParams.set("token", state.token);
  return parsed.href;
}

/// 展示用地址：不含令牌（日志、对话框用）。
export function displayPanelUrl(state: PanelState): string {
  const parsed = new URL(state.url);
  parsed.searchParams.delete("token");
  return parsed.href.replace(/\/$/, "");
}

export interface DaemonStatus {
  running: boolean;
  url?: string;
  pid?: number;
  exitCode?: number;
}

/// 解析 freehand-rs superagent status --json 的输出。
export function parseStatus(text: string): DaemonStatus | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  let value: Record<string, unknown>;
  try {
    value = JSON.parse(trimmed) as Record<string, unknown>;
  } catch {
    const line = trimmed.split(/\r?\n/).find((item) => item.trim().startsWith("{"));
    if (!line) return null;
    try {
      value = JSON.parse(line) as Record<string, unknown>;
    } catch {
      return null;
    }
  }
  const daemon = value.daemon && typeof value.daemon === "object" ? (value.daemon as Record<string, unknown>) : null;
  const url = daemon && typeof daemon.url === "string" ? daemon.url : undefined;
  const pid = daemon && typeof daemon.pid === "number" ? daemon.pid : undefined;
  const exitCode = typeof value.exitCode === "number" ? value.exitCode : undefined;
  return { running: Boolean(daemon && url), url, pid, exitCode };
}

/// 面板是否可达：用令牌调用 /api/superagent/ping（默认 2 秒超时）。
export async function pingPanel(state: PanelState, timeoutMs = 2000): Promise<boolean> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const response = await fetch(`${state.url.replace(/\/$/, "")}/api/superagent/ping`, {
      headers: { Authorization: `Bearer ${state.token}` },
      signal: controller.signal,
    });
    return response.ok;
  } catch {
    return false;
  } finally {
    clearTimeout(timer);
  }
}

export interface WaitOptions {
  timeoutMs?: number;
  intervalMs?: number;
  abort?: () => string | null;
  readState?: (directory: string) => PanelState | null;
  verify?: (state: PanelState) => Promise<boolean>;
}

/// 轮询等待面板就绪（web.json 出现且 ping 成功）；守护已退出时由 abort 返回错误文本。
export async function waitForPanel(directory: string, options: WaitOptions = {}): Promise<PanelState> {
  const timeoutMs = options.timeoutMs ?? 45000;
  const intervalMs = options.intervalMs ?? 300;
  const read = options.readState ?? readPanelState;
  const verify = options.verify ?? ((state: PanelState) => pingPanel(state));
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const aborted = options.abort ? options.abort() : null;
    if (aborted) throw new Error(aborted);
    const state = read(directory);
    if (state && (await verify(state))) return state;
    if (Date.now() >= deadline) {
      throw new Error(
        `SuperAgent 面板在 ${Math.round(timeoutMs / 1000)} 秒内没有就绪；请查看 ${path.join(directory, "log", "superagent.log")}，或运行 freehand-rs superagent doctor`
      );
    }
    await new Promise((resolve) => setTimeout(resolve, intervalMs));
  }
}

export interface DaemonHandle {
  exited: () => number | null;
  error?: () => string | null;
}

export interface StartOptions {
  binary: string;
  home: string;
  directory: string;
  timeoutMs?: number;
  intervalMs?: number;
  env?: NodeJS.ProcessEnv;
  spawnDaemon?: (binary: string, args: string[], env: NodeJS.ProcessEnv, cwd: string) => DaemonHandle;
  readState?: (directory: string) => PanelState | null;
  verify?: (state: PanelState) => Promise<boolean>;
}

/// 启动 SuperAgent 守护（独立进程，桌面应用退出后仍运行）并等待面板就绪，返回面板状态。
export async function startSuperagent(options: StartOptions): Promise<PanelState> {
  const read = options.readState ?? readPanelState;
  const verify = options.verify ?? ((state: PanelState) => pingPanel(state));
  const existing = read(options.directory);
  if (existing && (await verify(existing))) return existing;
  const env: NodeJS.ProcessEnv = {
    ...(options.env ?? process.env),
    FREEHAND_HOME: options.home,
    [STATE_DIR_ENV]: options.directory,
  };
  const args = ["superagent", "run", "--dir", options.directory];
  const handle = options.spawnDaemon
    ? options.spawnDaemon(options.binary, args, env, options.home)
    : spawnDaemon(options.binary, args, env, options.home);
  return waitForPanel(options.directory, {
    timeoutMs: options.timeoutMs,
    intervalMs: options.intervalMs,
    readState: read,
    verify,
    abort: () => {
      const error = handle.error ? handle.error() : null;
      if (error) return `SuperAgent 守护无法启动：${error}`;
      const code = handle.exited();
      return code === null
        ? null
        : `SuperAgent 守护已退出（退出码 ${code}）；请运行 freehand-rs superagent doctor 查看配置问题`;
    },
  });
}

/// 以独立进程启动守护（stdio 忽略、脱离父进程），桌面应用退出后它继续运行。
function spawnDaemon(binary: string, args: string[], env: NodeJS.ProcessEnv, cwd: string): DaemonHandle {
  let exitCode: number | null = null;
  let spawnError: string | null = null;
  let child;
  try {
    child = spawn(binary, args, { cwd, env, detached: true, stdio: "ignore", windowsHide: true });
  } catch (error) {
    spawnError = String((error as Error)?.message || error);
    return { exited: () => -1, error: () => spawnError };
  }
  child.once("error", (error) => {
    spawnError = error.message;
    exitCode = -1;
  });
  child.once("exit", (code) => {
    exitCode = code === null ? -1 : code;
  });
  child.unref();
  return { exited: () => exitCode, error: () => spawnError };
}

export interface CommandResult {
  code: number;
  stdout: string;
  stderr: string;
  error?: string;
}

function runCommand(
  binary: string,
  args: string[],
  env: NodeJS.ProcessEnv,
  cwd: string,
  timeoutMs: number
): Promise<CommandResult> {
  return new Promise((resolve) => {
    let stdout = "";
    let stderr = "";
    let settled = false;
    let timer: NodeJS.Timeout | undefined;
    const finish = (result: CommandResult): void => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      resolve(result);
    };
    let child;
    try {
      child = spawn(binary, args, { cwd, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
    } catch (error) {
      finish({ code: -1, stdout: "", stderr: "", error: String((error as Error)?.message || error) });
      return;
    }
    timer = setTimeout(() => {
      try {
        child.kill();
      } catch {
        /* already gone */
      }
      finish({ code: -1, stdout, stderr, error: `命令在 ${Math.round(timeoutMs / 1000)} 秒内没有结束` });
    }, timeoutMs);
    child.stdout?.on("data", (chunk: Buffer) => {
      stdout = (stdout + chunk.toString()).slice(-64000);
    });
    child.stderr?.on("data", (chunk: Buffer) => {
      stderr = (stderr + chunk.toString()).slice(-64000);
    });
    child.once("error", (error) => finish({ code: -1, stdout, stderr, error: error.message }));
    child.once("exit", (code) => finish({ code: code === null ? -1 : code, stdout, stderr }));
  });
}

/// 查询守护状态（`superagent status --json`）；退出码另附于结果。
export async function queryStatus(
  binary: string,
  home: string,
  directory: string,
  timeoutMs = 5000
): Promise<{ code: number; status: DaemonStatus | null; error?: string }> {
  const env: NodeJS.ProcessEnv = { ...process.env, FREEHAND_HOME: home, [STATE_DIR_ENV]: directory };
  const result = await runCommand(binary, ["superagent", "status", "--json", "--dir", directory], env, home, timeoutMs);
  const status = parseStatus(result.stdout) || parseStatus(result.stderr);
  return { code: result.code, status, error: result.error };
}

/// 停止守护（`superagent stop-daemon`）。
export async function stopSuperagent(binary: string, home: string, directory: string, timeoutMs = 15000): Promise<CommandResult> {
  const env: NodeJS.ProcessEnv = { ...process.env, FREEHAND_HOME: home, [STATE_DIR_ENV]: directory };
  return runCommand(binary, ["superagent", "stop-daemon", "--dir", directory], env, home, timeoutMs);
}
