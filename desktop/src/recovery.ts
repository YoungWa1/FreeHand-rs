// A last-mile write-ahead copy for renderer changes made while the local HTTP service is unavailable.
import * as fs from "node:fs";
import * as path from "node:path";

export type RecoveryData = Record<string, unknown>;

const allowed = (key: string): boolean => key.startsWith("freehand.") || ["folded", "next", "noside"].includes(key);
const isObject = (value: unknown): value is Record<string, unknown> =>
  Boolean(value) && typeof value === "object" && !Array.isArray(value);

export function read(file: string): RecoveryData {
  try {
    const data: unknown = JSON.parse(fs.readFileSync(file, "utf8"));
    return isObject(data) ? data : {};
  } catch {
    return {};
  }
}

function write(file: string, data: RecoveryData): void {
  const encoded = JSON.stringify(data);
  if (Buffer.byteLength(encoded) > 96_000_000) {
    throw new Error("Draft recovery storage exceeds 96 MB");
  }
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file + ".tmp", encoded, { mode: 0o600 });
  fs.renameSync(file + ".tmp", file);
}

export function save(file: string, changes: unknown): void {
  if (!isObject(changes)) return;
  const data = read(file);
  for (const [key, value] of Object.entries(changes)) {
    if (!allowed(key) || key.length > 200) throw new Error("Invalid UI preference key");
    data[key] = isObject(value) ? { ...(isObject(data[key]) ? data[key] : {}), ...value } : value;
  }
  write(file, data);
}

export function ack(file: string, changes: unknown): void {
  if (!isObject(changes)) return;
  const data = read(file);
  for (const [key, value] of Object.entries(changes)) {
    if (isObject(value) && isObject(data[key])) {
      const current = data[key] as Record<string, unknown>;
      for (const [part, entry] of Object.entries(value)) {
        if (JSON.stringify(current[part]) === JSON.stringify(entry)) delete current[part];
      }
      if (!Object.keys(current).length) delete data[key];
    } else if (data[key] === value) {
      delete data[key];
    }
  }
  write(file, data);
}
