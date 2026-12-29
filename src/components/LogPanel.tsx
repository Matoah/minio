import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { LogEntry } from '../types';
import { api, toAppError } from '../api/ipc';
import { filterLogs } from '../lib/format';

const LEVEL_OPTIONS: { id: string; label: string }[] = [
  { id: 'error', label: '错误' },
  { id: 'warn', label: '警告' },
  { id: 'info', label: '信息' },
  { id: 'debug', label: '调试' },
];

export function LogPanel({
  profileId,
  liveEntries,
  running,
  onToast,
  onCleared,
}: {
  profileId: string;
  liveEntries: LogEntry[];
  running: boolean;
  onToast: (kind: 'info' | 'error' | 'success', text: string) => void;
  onCleared?: () => void;
}) {
  const [history, setHistory] = useState<LogEntry[]>([]);
  const [keyword, setKeyword] = useState('');
  const [levels, setLevels] = useState<Set<string>>(new Set());
  const [autoScroll, setAutoScroll] = useState(true);
  const [paused, setPaused] = useState(false);
  const [frozen, setFrozen] = useState<LogEntry[]>([]);
  const [exportPath, setExportPath] = useState('');
  const [showExport, setShowExport] = useState(false);
  const viewRef = useRef<HTMLDivElement>(null);

  // Load history when profile changes or when a run ends.
  const loadHistory = useCallback(async () => {
    try {
      const h = await api.getHistoryLogs(profileId, 2000);
      setHistory(h);
    } catch {
      setHistory([]);
    }
  }, [profileId]);

  useEffect(() => {
    loadHistory();
  }, [loadHistory]);

  // Pause/resume: freeze visible snapshot at the moment of pausing.
  useEffect(() => {
    if (paused) {
      setFrozen(liveEntries);
    }
  }, [paused, liveEntries]);

  useEffect(() => {
    if (!running) {
      // When the process stops, merge live buffer into history view soon.
      const t = window.setTimeout(loadHistory, 400);
      return () => window.clearTimeout(t);
    }
  }, [running, loadHistory]);

  const source = running || paused ? (paused ? frozen : liveEntries) : history;

  const filtered = useMemo(() => {
    const levelSet = levels.size > 0 ? levels : null;
    return filterLogs(source, keyword, levelSet);
  }, [source, keyword, levels]);

  useEffect(() => {
    if (autoScroll && !paused && viewRef.current) {
      viewRef.current.scrollTop = viewRef.current.scrollHeight;
    }
  }, [filtered.length, autoScroll, paused]);

  const toggleLevel = (id: string) => {
    setLevels((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const copyLogs = async () => {
    const text = filtered
      .map((e) => `${e.timestamp} [${e.stream}] ${e.line}`)
      .join('\n');
    try {
      await navigator.clipboard.writeText(text);
      onToast('success', `已复制 ${filtered.length} 行日志`);
    } catch {
      onToast('error', '复制失败：无法访问剪贴板');
    }
  };

  const doExport = async () => {
    const dest = exportPath.trim();
    if (!dest) {
      onToast('error', '请输入导出文件路径');
      return;
    }
    try {
      const saved = await api.exportLogs(profileId, dest);
      onToast('success', `日志已导出到 ${saved}`);
      setShowExport(false);
      setExportPath('');
    } catch (e) {
      const err = toAppError(e);
      onToast('error', `${err.message}${err.suggestion ? `（${err.suggestion}）` : ''}`);
    }
  };

  return (
    <div data-testid="log-panel">
      <div className="log-toolbar">
        <input
          className="input"
          style={{ width: 200 }}
          placeholder="搜索日志关键词…"
          value={keyword}
          onChange={(e) => setKeyword(e.target.value)}
          data-testid="log-search"
        />
        {LEVEL_OPTIONS.map((l) => (
          <button
            key={l.id}
            className={`btn small ${levels.has(l.id) ? 'primary' : ''}`}
            onClick={() => toggleLevel(l.id)}
            data-testid={`log-level-${l.id}`}
          >
            {l.label}
          </button>
        ))}
        <label className="checkbox-row">
          <input
            type="checkbox"
            checked={autoScroll}
            onChange={(e) => setAutoScroll(e.target.checked)}
            data-testid="log-autoscroll"
          />
          自动滚动
        </label>
        <button
          className={`btn small ${paused ? 'primary' : ''}`}
          onClick={() => setPaused((v) => !v)}
          data-testid="log-pause"
        >
          {paused ? '继续滚动' : '暂停滚动'}
        </button>
        <button
          className="btn small"
          onClick={async () => {
            try {
              await api.clearLiveLogs(profileId);
              setHistory([]);
              setFrozen([]);
              onCleared?.();
              onToast('success', '已清空当前视图（不会删除历史日志文件）');
            } catch (e) {
              onToast('error', toAppError(e).message);
            }
          }}
          data-testid="log-clear"
        >
          清空当前视图
        </button>
        <button className="btn small" onClick={copyLogs} data-testid="log-copy">
          复制日志
        </button>
        <button
          className="btn small"
          onClick={() => setShowExport((v) => !v)}
          data-testid="log-export"
        >
          导出日志…
        </button>
      </div>

      {showExport && (
        <div className="alert warning" style={{ marginBottom: 10 }} data-testid="export-warning">
          <div style={{ width: '100%' }}>
            <div>
              导出前请确认日志中不包含敏感信息（日志已自动脱敏，但请自行复核）。
            </div>
            <div className="input-with-button" style={{ marginTop: 8 }}>
              <input
                className="input"
                placeholder="导出路径，例如 ~/Desktop/minio-logs.txt"
                value={exportPath}
                onChange={(e) => setExportPath(e.target.value)}
                data-testid="export-path"
              />
              <button className="btn primary small" onClick={doExport} data-testid="export-confirm">
                导出
              </button>
            </div>
          </div>
        </div>
      )}

      <div className="log-view" ref={viewRef} data-testid="log-view">
        {filtered.length === 0 ? (
          <div className="log-empty">
            {paused
              ? '已暂停（滚动暂停期间不接收新日志）'
              : source.length === 0
                ? running
                  ? '等待 Server 输出日志…'
                  : '暂无日志。启动服务后可在此查看实时输出。'
                : '没有匹配当前筛选条件的日志'}
          </div>
        ) : (
          filtered.map((e, i) => (
            <div key={`${e.seq}-${i}`} className={`log-line ${e.level}`}>
              <span className="log-ts">{e.timestamp}</span>
              <span className={`log-stream ${e.stream}`}>[{e.stream}]</span>
              <span className="log-msg">{e.line}</span>
            </div>
          ))
        )}
      </div>
      <div className="form-hint" style={{ marginTop: 6 }}>
        共 {filtered.length} 行（源 {source.length} 行）· 日志仅保存在本机，历史文件自动轮转（每个文件最大 5 MB）
      </div>
    </div>
  );
}
