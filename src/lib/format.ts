import type { ServiceState } from '../types';

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '-';
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let value = bytes / 1024;
  let idx = 0;
  while (value >= 1024 && idx < units.length - 1) {
    value /= 1024;
    idx += 1;
  }
  return `${value.toFixed(value >= 100 ? 0 : 1)} ${units[idx]}`;
}

export function formatUptime(startedAt: string | null, now: Date = new Date()): string {
  if (!startedAt) return '-';
  const start = Date.parse(startedAt);
  if (Number.isNaN(start)) return '-';
  let secs = Math.max(0, Math.floor((now.getTime() - start) / 1000));
  const days = Math.floor(secs / 86400);
  secs %= 86400;
  const hours = Math.floor(secs / 3600);
  secs %= 3600;
  const mins = Math.floor(secs / 60);
  secs %= 60;
  if (days > 0) return `${days} 天 ${hours} 小时`;
  if (hours > 0) return `${hours} 小时 ${mins} 分钟`;
  if (mins > 0) return `${mins} 分钟 ${secs} 秒`;
  return `${secs} 秒`;
}

export function formatDateTime(iso: string | null): string {
  if (!iso) return '-';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString('zh-CN', { hour12: false });
}

export const STATE_LABELS: Record<ServiceState, string> = {
  notInstalled: '未安装',
  stopped: '已停止',
  starting: '启动中',
  running: '运行中',
  stopping: '停止中',
  abnormal: '异常',
  configError: '配置错误',
};

export const STATE_TONE: Record<ServiceState, 'ok' | 'busy' | 'bad' | 'idle'> = {
  notInstalled: 'idle',
  stopped: 'idle',
  starting: 'busy',
  running: 'ok',
  stopping: 'busy',
  abnormal: 'bad',
  configError: 'bad',
};

export function isLoopback(addr: string): boolean {
  return addr === '127.0.0.1' || addr === 'localhost' || addr === '::1';
}

export function validatePasswordStrength(pw: string): {
  score: 0 | 1 | 2 | 3;
  label: string;
} {
  let score = 0;
  if (pw.length >= 8) score += 1;
  if (/[A-Za-z]/.test(pw) && /\d/.test(pw)) score += 1;
  if (pw.length >= 12 || /[^A-Za-z0-9]/.test(pw)) score += 1;
  const labels = ['太弱', '较弱', '中等', '强'];
  const clamped = Math.min(3, score) as 0 | 1 | 2 | 3;
  return { score: clamped, label: labels[clamped] };
}

/** Case-insensitive substring filter for log lines. */
export function filterLogs<T extends { line: string; level: string; stream: string }>(
  entries: T[],
  keyword: string,
  levels: Set<string> | null,
): T[] {
  const kw = keyword.trim().toLowerCase();
  return entries.filter((e) => {
    if (levels && !levels.has(e.level)) return false;
    if (kw && !e.line.toLowerCase().includes(kw)) return false;
    return true;
  });
}
