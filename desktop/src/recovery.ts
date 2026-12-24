// A last-mile write-ahead copy for renderer changes made while the local HTTP service is unavailable.
import * as fs from "node:fs";
import * as path from "node:path";

export type RecoveryData = Record<string, unknown>;

const allowed = (key: string): boolean => key.startsWith("freehand.") || ["folded", "next", "noside"].includes(key);
const isObject = (value: unknown): value is Record<string, unknown> =>
  Boolean(value) && typeof value === "object" && !Array.isArray(value);
const MAX_TOTAL_BYTES = 96_000_000;
const MAX_VALUE_BYTES = 48_000_000;
const MAX_KEYS = 100;

export function read(file: string): RecoveryData {
  try {
    const data: unknown = JSON.parse(fs.readFileSync(file, "utf8"));
    return isObject(data) ? data : {};
  } catch {
    return {};
  }
}

async function readAsync(file: string): Promise<RecoveryData> {
  try {
    const data: unknown = JSON.parse(await fs.promises.readFile(file, "utf8"));
    return isObject(data) ? data : {};
  } catch {
    return {};
  }
}

async function writeAsync(file: string, data: RecoveryData): Promise<void> {
  const encoded = JSON.stringify(data);
  if (Buffer.byteLength(encoded) > MAX_TOTAL_BYTES) throw new Error("Draft recovery storage exceeds 96 MB");
  await fs.promises.mkdir(path.dirname(file), { recursive: true });
  const temp = `${file}.tmp-${process.pid}`;
  await fs.promises.writeFile(temp, encoded, { mode: 0o600 });
  await fs.promises.rename(temp, file);
}

let queue: Promise<void> = Promise.resolve();
function enqueue(work: () => Promise<void>): Promise<void> {
  const next = queue.then(work, work);
  queue = next.catch(() => undefined);
  return next;
}

/// M-6（2026-12-24）：异步串行队列合并读改写，不阻塞 Electron 主进程事件循环。
export function save(file: string, changes: unknown): Promise<void> {
  return enqueue(async () => {
    if (!isObject(changes)) return;
    const data = await readAsync(file);
    let keys = Object.keys(data).length;
    for (const [key, value] of Object.entries(changes)) {
      if (!allowed(key) || key.length > 200) throw new Error("Invalid UI preference key");
      if (Buffer.byteLength(JSON.stringify(value)) > MAX_VALUE_BYTES) throw new Error("Draft recovery value exceeds 48 MB");
      if (!(key in data)) {
        if (keys >= MAX_KEYS) throw new Error("Too many UI preference keys");
        keys += 1;
      }
      data[key] = isObject(value) ? { ...(isObject(data[key]) ? data[key] : {}), ...value } : value;
    }
    await writeAsync(file, data);
  });
}

export function ack(file: string, changes: unknown): Promise<void> {
  return enqueue(async () => {
    if (!isObject(changes)) return;
    const data = await readAsync(file);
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
    await writeAsync(file, data);
  });
}
