import { describe, expect, it } from 'vitest';
import {
  STATE_LABELS,
  STATE_TONE,
  filterLogs,
  formatBytes,
  formatDateTime,
  formatUptime,
  isLoopback,
  validatePasswordStrength,
} from '../../src/lib/format';

describe('formatBytes', () => {
  it('formats bytes, KB, MB, GB', () => {
    expect(formatBytes(0)).toBe('0 B');
    expect(formatBytes(1023)).toBe('1023 B');
    expect(formatBytes(1024)).toBe('1.0 KB');
    expect(formatBytes(1024 * 1024)).toBe('1.0 MB');
    expect(formatBytes(1.5 * 1024 * 1024 * 1024)).toBe('1.5 GB');
    expect(formatBytes(-1)).toBe('-');
  });
});

describe('formatUptime', () => {
  const start = '2026-01-01T00:00:00Z';
  it('shows seconds for short uptime', () => {
    const now = new Date(Date.parse(start) + 42 * 1000);
    expect(formatUptime(start, now)).toBe('42 秒');
  });
  it('shows minutes and seconds', () => {
    const now = new Date(Date.parse(start) + (3 * 60 + 5) * 1000);
    expect(formatUptime(start, now)).toBe('3 分钟 5 秒');
  });
  it('shows hours and minutes', () => {
    const now = new Date(Date.parse(start) + (2 * 3600 + 15 * 60) * 1000);
    expect(formatUptime(start, now)).toBe('2 小时 15 分钟');
  });
  it('shows days and hours', () => {
    const now = new Date(Date.parse(start) + (3 * 86400 + 4 * 3600) * 1000);
    expect(formatUptime(start, now)).toBe('3 天 4 小时');
  });
  it('handles null and invalid', () => {
    expect(formatUptime(null)).toBe('-');
    expect(formatUptime('not-a-date')).toBe('-');
  });
});

describe('formatDateTime', () => {
  it('handles null and invalid', () => {
    expect(formatDateTime(null)).toBe('-');
    expect(formatDateTime('not-a-date')).toBe('not-a-date');
  });
  it('formats iso dates', () => {
    const out = formatDateTime('2026-01-02T03:04:05Z');
    expect(out).not.toBe('-');
    expect(out).toContain('2026');
  });
});

describe('state labels and tones', () => {
  it('covers every ServiceState', () => {
    const states = [
      'notInstalled',
      'stopped',
      'starting',
      'running',
      'stopping',
      'abnormal',
      'configError',
    ] as const;
    for (const s of states) {
      expect(STATE_LABELS[s]).toBeTruthy();
      expect(['ok', 'busy', 'bad', 'idle']).toContain(STATE_TONE[s]);
    }
  });
});

describe('isLoopback', () => {
  it('recognises loopback addresses', () => {
    expect(isLoopback('127.0.0.1')).toBe(true);
    expect(isLoopback('localhost')).toBe(true);
    expect(isLoopback('::1')).toBe(true);
    expect(isLoopback('0.0.0.0')).toBe(false);
    expect(isLoopback('192.168.1.10')).toBe(false);
  });
});

describe('validatePasswordStrength', () => {
  it('scores weak passwords 0-1', () => {
    expect(validatePasswordStrength('abc').score).toBe(0);
    expect(validatePasswordStrength('abcdefgh').score).toBe(1);
  });
  it('scores medium and strong passwords higher', () => {
    expect(validatePasswordStrength('abcdefg1').score).toBe(2);
    expect(validatePasswordStrength('Abcdefgh1234!').score).toBe(3);
    expect(validatePasswordStrength('Abcdefgh1234!').label).toBe('强');
  });
});

describe('filterLogs', () => {
  const entries = [
    { line: 'INFO: starting server', level: 'info', stream: 'stdout' },
    { line: 'ERROR: address already in use', level: 'error', stream: 'stderr' },
    { line: 'WARN: no license', level: 'warn', stream: 'stdout' },
  ];
  it('filters by keyword case-insensitively', () => {
    expect(filterLogs(entries, 'ERROR', null)).toHaveLength(1);
    expect(filterLogs(entries, 'server', null)).toHaveLength(1);
  });
  it('filters by level set', () => {
    expect(filterLogs(entries, '', new Set(['error', 'warn']))).toHaveLength(2);
  });
  it('combines keyword and level', () => {
    expect(filterLogs(entries, 'license', new Set(['error']))).toHaveLength(0);
    expect(filterLogs(entries, 'license', new Set(['warn']))).toHaveLength(1);
  });
  it('returns all for empty keyword and null levels', () => {
    expect(filterLogs(entries, '   ', null)).toHaveLength(3);
  });
});
