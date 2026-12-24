// 审批门默认配置：桌面打包版首次启动（数据目录下没有 extras.json）时写入默认 deny 配置。
// 已有 extras.json 时绝不覆盖（用户可能通过 --setup 或手工改成 ask / yolo / off）。
import * as fs from "node:fs";
import * as path from "node:path";

export interface DefaultExtras {
  approval: { enabled: boolean; mode: string; extra_patterns: string[] };
}

export const DEFAULT_EXTRAS: DefaultExtras = {
  approval: { enabled: true, mode: "deny", extra_patterns: [] },
};

export function ensureExtrasConfig(home: string): "created" | "exists" {
  const file = path.join(home, "extras.json");
  if (fs.existsSync(file)) return "exists";
  fs.mkdirSync(home, { recursive: true });
  const temp = `${file}.tmp-${process.pid}`;
  fs.writeFileSync(temp, JSON.stringify(DEFAULT_EXTRAS, null, 2) + "\n");
  fs.renameSync(temp, file);
  return "created";
}
