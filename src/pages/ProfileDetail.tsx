import { useCallback, useEffect, useState } from 'react';
import { api, toAppError } from '../api/ipc';
import type {
  CheckItem,
  LogEntry,
  Profile,
  ServiceStatus,
  ValidationReport,
} from '../types';
import { STATE_LABELS, formatDateTime, formatUptime, isLoopback } from '../lib/format';
import { CheckList, ConfirmDialog, CopyButton, StateBadge, StatusDot } from '../components/ui';
import { LogPanel } from '../components/LogPanel';

type Tab = 'overview' | 'config' | 'logs' | 'diagnostics';

export function ProfileDetail({
  profile,
  status,
  liveLogs,
  onClearLiveLogs,
  onRefresh,
  onEdit,
  onDeleted,
  onToast,
  onDuplicate,
}: {
  profile: Profile;
  status: ServiceStatus;
  liveLogs: LogEntry[];
  onClearLiveLogs: () => void;
  onRefresh: () => Promise<void>;
  onEdit: () => void;
  onDeleted: () => void;
  onToast: (kind: 'info' | 'error' | 'success', text: string) => void;
  onDuplicate: () => void;
}) {
  const [tab, setTab] = useState<Tab>('overview');
  const [busy, setBusy] = useState<string | null>(null);
  const [preflight, setPreflight] = useState<ValidationReport | null>(null);
  const [showStartCheck, setShowStartCheck] = useState(false);
  const [confirm, setConfirm] = useState<null | {
    kind: 'delete' | 'force' | 'create-dir' | 'data-delete';
    title: string;
    body: React.ReactNode;
    confirmLabel: string;
    danger: boolean;
  }>(null);
  const [actionError, setActionError] = useState<{ message: string; suggestion: string | null } | null>(null);
  const [, setStartedAtTick] = useState(0);

  // Tick uptime every second while running.
  useEffect(() => {
    if (status.state !== 'running') return;
    const t = window.setInterval(() => setStartedAtTick((v) => v + 1), 1000);
    return () => window.clearInterval(t);
  }, [status.state]);

  const isRunning = status.state === 'running';
  const isBusy = status.state === 'starting' || status.state === 'stopping' || busy !== null;

  const runAction = useCallback(
    async (label: string, fn: () => Promise<void>) => {
      setBusy(label);
      setActionError(null);
      try {
        await fn();
        await onRefresh();
      } catch (e) {
        const err = toAppError(e);
        setActionError({ message: err.message, suggestion: err.suggestion });
        onToast('error', err.message);
      } finally {
        setBusy(null);
      }
    },
    [onRefresh, onToast],
  );

  const start = useCallback(
    async (allowCreateDataDir: boolean) => {
      setShowStartCheck(false);
      await runAction('start', async () => {
        await api.startProfile(profile.id, allowCreateDataDir);
        onToast('success', 'MinIO Server 已启动');
      });
    },
    [onToast, profile.id, runAction],
  );

  const onClickStart = useCallback(async () => {
    setActionError(null);
    setBusy('check');
    try {
      const report = await api.checkProfileStart(profile.id, false);
      setPreflight(report);
      if (report.ok) {
        setBusy(null);
        await start(false);
      } else {
        setShowStartCheck(true);
        setBusy(null);
      }
    } catch (e) {
      setBusy(null);
      const err = toAppError(e);
      setActionError({ message: err.message, suggestion: err.suggestion });
    }
  }, [profile.id, start]);

  const onClickStop = useCallback(() => {
    void runAction('stop', async () => {
      await api.stopProfile(profile.id);
      onToast('success', 'MinIO Server 已停止');
    });
  }, [onToast, profile.id, runAction]);

  const onClickRestart = useCallback(async () => {
    setActionError(null);
    setBusy('restart');
    try {
      const report = await api.checkProfileStart(profile.id, true);
      if (!report.ok) {
        setPreflight(report);
        setShowStartCheck(true);
        setBusy(null);
        return;
      }
      setBusy(null);
      await runAction('restart', async () => {
        await api.restartProfile(profile.id, true);
        onToast('success', 'MinIO Server 已重启');
      });
    } catch (e) {
      setBusy(null);
      const err = toAppError(e);
      setActionError({ message: err.message, suggestion: err.suggestion });
    }
  }, [onToast, profile.id, runAction]);

  const onClickOpenConsole = useCallback(async () => {
    try {
      await api.openConsole(profile.id);
    } catch (e) {
      const err = toAppError(e);
      onToast('error', err.message);
    }
  }, [onToast, profile.id]);

  const onClickCopyInfo = useCallback(async () => {
    try {
      const info = await api.connectionInfo(profile.id);
      const text = [
        `S3 Endpoint: ${info.apiEndpoint}`,
        `Console: ${info.consoleUrl}`,
        `Access Key: ${info.rootUser}`,
      ].join('\n');
      await navigator.clipboard.writeText(text);
      onToast('success', '已复制连接信息（不含密码）');
    } catch (e) {
      onToast('error', toAppError(e).message);
    }
  }, [onToast, profile.id]);

  const onDelete = useCallback(() => {
    setConfirm({
      kind: 'delete',
      title: '删除配置',
      danger: true,
      confirmLabel: '删除配置（保留数据）',
      body: (
        <div>
          <p>
            确定删除配置「<strong>{profile.name}</strong>」吗？
          </p>
          <p>
            此操作<strong>只删除应用中的配置记录与保存的凭证</strong>，不会删除数据目录：
          </p>
          <div className="mono" style={{ background: 'var(--bg)', padding: 8, borderRadius: 6 }}>
            {profile.dataPath}
          </div>
          <p style={{ marginTop: 8 }}>数据目录中的对象数据将完整保留，可稍后手动处理。</p>
        </div>
      ),
    });
  }, [profile.dataPath, profile.name]);

  const onForceKill = useCallback(() => {
    setConfirm({
      kind: 'force',
      title: '强制结束 MinIO Server',
      danger: true,
      confirmLabel: '强制结束进程',
      body: (
        <div>
          <p>
            强制结束会立即向进程发送 SIGKILL，可能导致正在进行的写入中断或数据未刷盘。
          </p>
          <p>仅在正常停止超时或进程无响应时使用。确定强制结束吗？</p>
        </div>
      ),
    });
  }, []);

  const doConfirm = useCallback(async () => {
    if (!confirm) return;
    const kind = confirm.kind;
    if (kind === 'create-dir') {
      setConfirm(null);
      setPreflight(null);
      await start(true);
      return;
    }
    if (kind === 'delete') {
      setConfirm(null);
      await runAction('delete', async () => {
        await api.deleteProfile(profile.id);
        onToast('success', '配置已删除（数据目录已保留）');
        onDeleted();
      });
      return;
    }
    if (kind === 'force') {
      setConfirm(null);
      await runAction('force', async () => {
        await api.forceKillProfile(profile.id);
        onToast('success', '已强制结束 MinIO Server 进程');
      });
    }
  }, [confirm, onDeleted, onToast, profile.id, runAction, start]);

  const startCheckFailed = preflight ? !preflight.ok : false;
  const hasCreateDir = preflight?.canCreateDataDir ?? false;

  const statusMessage = status.message;
  const statusSuggestion = status.suggestion;

  return (
    <div data-testid="profile-detail">
      <div className="page-header">
        <div>
          <h1 className="page-title" data-testid="detail-title">
            {profile.name}
          </h1>
          <p className="page-subtitle">
            {profile.description || '未填写描述'} · Server {profile.serverVersion}
          </p>
        </div>
        <div className="toolbar" style={{ marginTop: 0 }}>
          <button className="btn" onClick={onEdit} disabled={isRunning} data-testid="edit-profile">
            编辑配置
          </button>
          <button className="btn" onClick={onDuplicate} disabled={isBusy} data-testid="duplicate-profile">
            复制配置
          </button>
          <button className="btn danger" onClick={onDelete} disabled={isRunning || isBusy} data-testid="delete-profile">
            删除配置
          </button>
        </div>
      </div>

      <div className="card">
        <div className="status-hero">
          <div className="status-hero-main">
            <StatusDot state={status.state} />
            <div>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <strong style={{ fontSize: 15 }}>运行状态</strong>
                <StateBadge state={status.state} />
                {status.pid !== null && (
                  <span className="mono" style={{ color: 'var(--text-secondary)' }}>
                    PID {status.pid}
                  </span>
                )}
              </div>
              <div style={{ color: 'var(--text-secondary)', marginTop: 3 }}>
                {status.state === 'running' && (
                  <>已运行 {formatUptime(status.startedAt)} · 启动于 {formatDateTime(status.startedAt)}</>
                )}
                {status.state === 'stopped' && '当前配置对应的服务未运行'}
                {status.state === 'notInstalled' && `尚未安装 Server ${profile.serverVersion}`}
                {status.state === 'starting' && '进程已启动，等待健康检查…'}
                {status.state === 'stopping' && '正在停止进程…'}
                {status.state === 'abnormal' && (statusMessage || '服务异常')}
                {status.state === 'configError' && (statusMessage || '配置校验未通过')}
              </div>
              {(statusSuggestion || actionError) && (
                <div className="alert warning" style={{ marginTop: 8 }} data-testid="status-suggestion">
                  <div>
                    <div>{actionError?.message ?? statusMessage}</div>
                    {(actionError?.suggestion ?? statusSuggestion) && (
                      <div style={{ marginTop: 3 }}>
                        建议：{actionError?.suggestion ?? statusSuggestion}
                      </div>
                    )}
                  </div>
                </div>
              )}
            </div>
          </div>
          <div className="toolbar" style={{ marginTop: 0 }}>
            {(status.state === 'stopped' || status.state === 'abnormal' || status.state === 'configError' || status.state === 'notInstalled') && (
              <button
                className="btn primary"
                onClick={onClickStart}
                disabled={isBusy}
                data-testid="start-profile"
              >
                {busy === 'start' || busy === 'check' ? <span className="spinner" /> : null}
                启动
              </button>
            )}
            {(status.state === 'running' || status.state === 'starting') && (
              <button className="btn" onClick={onClickStop} disabled={isBusy} data-testid="stop-profile">
                停止
              </button>
            )}
            {(status.state === 'running' || status.state === 'starting') && (
              <button className="btn" onClick={onClickRestart} disabled={isBusy} data-testid="restart-profile">
                重启
              </button>
            )}
            {(status.state === 'stopping' || busy === 'stop-timeout') && (
              <button className="btn danger" onClick={onForceKill} data-testid="force-kill-profile">
                强制结束
              </button>
            )}
            <button
              className="btn"
              onClick={onClickOpenConsole}
              disabled={!isRunning}
              data-testid="open-console"
              title={isRunning ? '在浏览器中打开 MinIO Console' : '启动服务后可打开 Console'}
            >
              打开 Console
            </button>
            <button className="btn" onClick={onClickCopyInfo} data-testid="copy-connection">
              复制连接信息
            </button>
            <button
              className="btn ghost"
              onClick={() => onRefresh()}
              data-testid="refresh-status"
              title="刷新状态"
            >
              刷新
            </button>
          </div>
        </div>

        <div className="endpoint-grid">
          <div className="endpoint-box">
            <div className="endpoint-label">API Endpoint (S3)</div>
            <div className="endpoint-value">
              <span data-testid="api-endpoint">{status.apiEndpoint}</span>
              <CopyButton text={status.apiEndpoint} />
            </div>
          </div>
          <div className="endpoint-box">
            <div className="endpoint-label">Console</div>
            <div className="endpoint-value">
              <span data-testid="console-url">{status.consoleUrl}</span>
              <CopyButton text={status.consoleUrl} />
            </div>
          </div>
        </div>
        {(!isLoopback(profile.apiAddress) || !isLoopback(profile.consoleAddress)) && (
          <div className="alert warning" style={{ marginTop: 10 }} data-testid="detail-lan-warning">
            <div>
              该配置监听非本机地址（{profile.apiAddress} / {profile.consoleAddress}），局域网内其他设备可以访问。
            </div>
          </div>
        )}
        {status.otherRunningProfileId && (
          <div className="alert info" style={{ marginTop: 10 }}>
            <div>另一个配置的实例正在运行（{status.otherRunningProfileId}）。MVP 仅支持单实例运行，请先停止该实例。</div>
          </div>
        )}
      </div>

      {showStartCheck && preflight && (
        <div className="card" data-testid="start-check-card">
          <div className="card-title">启动前检查</div>
          {startCheckFailed ? (
            <div className="alert error" style={{ marginBottom: 10 }}>
              <div>存在未通过的检查项，请按建议处理后重试。</div>
            </div>
          ) : (
            <div className="alert ok" style={{ marginBottom: 10 }}>
              <div>所有检查项通过，可以启动。</div>
            </div>
          )}
          <CheckList checks={preflight.checks} />
          <div className="toolbar">
            {hasCreateDir && (
              <button
                className="btn primary"
                onClick={() => setConfirm({
                  kind: 'create-dir',
                  title: '创建数据目录',
                  danger: false,
                  confirmLabel: '确认创建并启动',
                  body: (
                    <div>
                      <p>数据目录尚不存在：</p>
                      <div className="mono" style={{ background: 'var(--bg)', padding: 8, borderRadius: 6 }}>
                        {profile.dataPath}
                      </div>
                      <p style={{ marginTop: 8 }}>确认后将创建该目录并启动 MinIO Server。是否继续？</p>
                    </div>
                  ),
                })}
                data-testid="create-data-dir"
              >
                确认创建数据目录
              </button>
            )}
            {preflight.ok && (
              <button className="btn primary" onClick={() => start(false)} data-testid="confirm-start">
                重新检查并启动
              </button>
            )}
            <button className="btn" onClick={() => setShowStartCheck(false)}>
              关闭
            </button>
          </div>
        </div>
      )}

      <div className="tabs" role="tablist">
        {(
          [
            ['overview', '概览'],
            ['config', '配置参数'],
            ['logs', '运行日志'],
            ['diagnostics', '诊断'],
          ] as [Tab, string][]
        ).map(([id, label]) => (
          <button
            key={id}
            role="tab"
            aria-selected={tab === id}
            className={`tab ${tab === id ? 'active' : ''}`}
            onClick={() => setTab(id)}
            data-testid={`tab-${id}`}
          >
            {label}
          </button>
        ))}
      </div>

      {tab === 'overview' && (
        <div className="card" data-testid="tab-overview-panel">
          <div className="kv-grid">
            <div className="kv-key">配置 ID</div>
            <div className="kv-value mono">{profile.id}</div>
            <div className="kv-key">状态</div>
            <div className="kv-value">{STATE_LABELS[status.state]}</div>
            <div className="kv-key">Server 版本</div>
            <div className="kv-value mono">{profile.serverVersion}</div>
            <div className="kv-key">数据目录</div>
            <div className="kv-value mono">{profile.dataPath}</div>
            <div className="kv-key">API 监听</div>
            <div className="kv-value mono">{profile.apiAddress}:{profile.apiPort}</div>
            <div className="kv-key">Console 监听</div>
            <div className="kv-value mono">{profile.consoleAddress}:{profile.consolePort}</div>
            <div className="kv-key">Root 用户名</div>
            <div className="kv-value mono">{profile.rootUser}</div>
            <div className="kv-key">Root 密码</div>
            <div className="kv-value">已保存在 macOS Keychain（不写入配置文件）</div>
            <div className="kv-key">创建时间</div>
            <div className="kv-value">{formatDateTime(profile.createdAt)}</div>
            <div className="kv-key">更新时间</div>
            <div className="kv-value">{formatDateTime(profile.updatedAt)}</div>
            <div className="kv-key">最近退出</div>
            <div className="kv-value">{formatDateTime(status.lastExitAt)}</div>
          </div>
          {profile.extraArgs.length > 0 && (
            <>
              <div className="section-title">额外启动参数</div>
              <div className="mono">{profile.extraArgs.join(' ')}</div>
            </>
          )}
          {Object.keys(profile.envVars).length > 0 && (
            <>
              <div className="section-title">环境变量</div>
              <div className="mono">
                {Object.entries(profile.envVars).map(([k, v]) => (
                  <div key={k}>
                    {k}={v}
                  </div>
                ))}
              </div>
            </>
          )}
        </div>
      )}

      {tab === 'config' && (
        <div className="card" data-testid="tab-config-panel">
          <div className="form-grid">
            <div className="form-field">
              <span className="form-label">配置名称</span>
              <span>{profile.name}</span>
            </div>
            <div className="form-field">
              <span className="form-label">配置描述</span>
              <span>{profile.description || '—'}</span>
            </div>
            <div className="form-field">
              <span className="form-label">Server 版本</span>
              <span className="mono">{profile.serverVersion}</span>
            </div>
            <div className="form-field">
              <span className="form-label">自动启动</span>
              <span>{profile.autoStart ? '应用启动时自动启动' : '不自动启动'}</span>
            </div>
            <div className="form-field span-2">
              <span className="form-label">数据目录</span>
              <span className="mono">{profile.dataPath}</span>
            </div>
            <div className="form-field">
              <span className="form-label">API 监听地址与端口</span>
              <span className="mono">{profile.apiAddress}:{profile.apiPort}</span>
            </div>
            <div className="form-field">
              <span className="form-label">Console 监听地址与端口</span>
              <span className="mono">{profile.consoleAddress}:{profile.consolePort}</span>
            </div>
            <div className="form-field">
              <span className="form-label">Root 用户名</span>
              <span className="mono">{profile.rootUser}</span>
            </div>
            <div className="form-field">
              <span className="form-label">凭证引用</span>
              <span className="mono">{profile.rootPasswordRef}</span>
            </div>
          </div>
          {isRunning && (
            <div className="alert info" style={{ marginTop: 12 }}>
              <div>服务运行中：修改配置需先停止服务（数据目录等参数在下次启动时生效）。</div>
            </div>
          )}
          <div className="toolbar">
            <button className="btn" onClick={onEdit} disabled={isRunning} data-testid="edit-profile-tab">
              编辑配置
            </button>
          </div>
        </div>
      )}

      {tab === 'logs' && (
        <div className="card">
          <LogPanel
            profileId={profile.id}
            liveEntries={liveLogs}
            running={isRunning}
            onToast={onToast}
            onCleared={onClearLiveLogs}
          />
        </div>
      )}

      {tab === 'diagnostics' && (
        <div className="card" data-testid="tab-diagnostics-panel">
          <div className="card-title">诊断信息</div>
          <p className="form-hint">
            使用「运行检查」确认 Server 二进制、端口、数据目录与凭证状态。
          </p>
          <div className="toolbar">
            <button
              className="btn primary"
              onClick={async () => {
                setBusy('diagnose');
                try {
                  const report = await api.checkProfileStart(profile.id, false);
                  setPreflight(report);
                  setShowStartCheck(true);
                  onToast(report.ok ? 'success' : 'info', report.ok ? '所有检查通过' : '发现问题，请查看检查结果');
                } catch (e) {
                  onToast('error', toAppError(e).message);
                } finally {
                  setBusy(null);
                }
              }}
              disabled={busy !== null}
              data-testid="run-diagnostics"
            >
              {busy === 'diagnose' ? <span className="spinner" /> : null}
              运行检查
            </button>
          </div>
          {preflight && (
            <div style={{ marginTop: 12 }}>
              <CheckList checks={preflight.checks as CheckItem[]} />
            </div>
          )}
          {status.message && (
            <div className="alert warning" style={{ marginTop: 12 }}>
              <div>
                <div>{status.message}</div>
                {status.suggestion && <div style={{ marginTop: 4 }}>建议：{status.suggestion}</div>}
              </div>
            </div>
          )}
        </div>
      )}

      {confirm && (
        <ConfirmDialog
          title={confirm.title}
          danger={confirm.danger}
          confirmLabel={confirm.confirmLabel}
          busy={busy !== null}
          onConfirm={doConfirm}
          onCancel={() => setConfirm(null)}
          testId="confirm-dialog"
        >
          {confirm.body}
        </ConfirmDialog>
      )}
    </div>
  );
}
