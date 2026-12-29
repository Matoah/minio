import { useCallback, useEffect, useMemo, useState } from 'react';
import { api, EVENTS, listen, toAppError } from './api/ipc';
import type { ExitConfirmPayload, LogEventPayload, NotifyPayload } from './api/ipc';
import type {
  AppSettings,
  CatalogEntry,
  DownloadProgress,
  EnvironmentInfo,
  InstalledServer,
  LogEntry,
  Profile,
  ProfileTemplate,
  ProfileWithStatus,
  ServiceStatus,
} from './types';
import { STATE_LABELS, formatUptime, formatDateTime } from './lib/format';
import { Modal, StatusDot, ToastStack, useToasts } from './components/ui';
import { ProfileForm } from './components/ProfileForm';
import { ProfileDetail } from './pages/ProfileDetail';
import { VersionsPage } from './pages/VersionsPage';
import { SettingsPage } from './pages/SettingsPage';
import { Onboarding } from './pages/Onboarding';

type Route = { page: 'profile' } | { page: 'versions' } | { page: 'settings' };

export default function App() {
  const { toasts, push, dismiss } = useToasts();
  const [environment, setEnvironment] = useState<EnvironmentInfo | null>(null);
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [profiles, setProfiles] = useState<ProfileWithStatus[]>([]);
  const [catalog, setCatalog] = useState<CatalogEntry[]>([]);
  const [installed, setInstalled] = useState<InstalledServer[]>([]);
  const [templates, setTemplates] = useState<ProfileTemplate[]>([]);
  const [route, setRoute] = useState<Route>({ page: 'profile' });
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [liveLogs, setLiveLogs] = useState<Record<string, LogEntry[]>>({});
  const [downloads, setDownloads] = useState<Record<string, DownloadProgress>>({});
  const [showCreate, setShowCreate] = useState(false);
  const [editing, setEditing] = useState<Profile | null>(null);
  const [exitConfirm, setExitConfirm] = useState(false);
  const [exitBusy, setExitBusy] = useState(false);
  const [booting, setBooting] = useState(true);
  const [bootError, setBootError] = useState<string | null>(null);
  const [showHelp, setShowHelp] = useState(false);
  const [search, setSearch] = useState('');
  const [sortBy, setSortBy] = useState<'name' | 'state' | 'port'>('name');

  const refreshAll = useCallback(async () => {
    const [env, s, profs, cat, inst, tpl] = await Promise.all([
      api.environment(),
      api.getSettings(),
      api.listProfiles(),
      api.listCatalog(),
      api.listInstalledServers(),
      api.listTemplates(),
    ]);
    setEnvironment(env);
    setSettings(s);
    setProfiles(profs);
    setCatalog(cat);
    setInstalled(inst);
    setTemplates(tpl);
  }, []);

  const refreshProfiles = useCallback(async () => {
    try {
      const profs = await api.listProfiles();
      setProfiles(profs);
    } catch {
      /* keep previous list; transient errors shouldn't wipe the UI */
    }
  }, []);

  const refreshCatalog = useCallback(async () => {
    try {
      const [cat, inst] = await Promise.all([api.listCatalog(), api.listInstalledServers()]);
      setCatalog(cat);
      setInstalled(inst);
    } catch {
      /* ignore */
    }
  }, []);

  // Initial load
  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        await refreshAll();
      } catch (e) {
        if (!cancelled) setBootError(toAppError(e).message);
      } finally {
        if (!cancelled) setBooting(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [refreshAll]);

  // Choose initial selection once settings arrive.
  useEffect(() => {
    if (!settings) return;
    if (selectedId) return;
    const preferred =
      settings.defaultProfileId ??
      settings.selectedProfileId ??
      profiles[0]?.profile.id ??
      null;
    if (preferred && profiles.some((p) => p.profile.id === preferred)) {
      setSelectedId(preferred);
    }
  }, [settings, profiles, selectedId]);

  // Event subscriptions
  useEffect(() => {
    let cancelled = false;
    const unsubs: Array<() => void> = [];
    const register = async <T,>(event: string, handler: (payload: T) => void) => {
      const unsub = await listen<T>(event, handler);
      if (cancelled) {
        unsub();
      } else {
        unsubs.push(unsub);
      }
    };
    void (async () => {
      await register<ServiceStatus>(EVENTS.status, (status) => {
          setProfiles((prev) =>
            prev.map((p) =>
              p.profile.id === status.profileId ? { ...p, status } : p,
            ),
          );
        },
      );
      await register<LogEventPayload>(EVENTS.log, ({ profileId, entry }) => {
        setLiveLogs((prev) => {
          const list = prev[profileId] ?? [];
          const next = [...list, entry];
          if (next.length > 5000) next.splice(0, next.length - 5000);
          return { ...prev, [profileId]: next };
        });
      });
      await register<DownloadProgress>(EVENTS.download, (progress) => {
        setDownloads((prev) => ({ ...prev, [progress.version]: progress }));
        if (progress.phase === 'done') {
          void refreshCatalog();
        }
      });
      await register<NotifyPayload>(EVENTS.notify, (payload) => {
        push('info', `${payload.title}：${payload.body}`);
      });
      await register<ExitConfirmPayload>(EVENTS.exitConfirm, () => {
        setExitConfirm(true);
      });
    })();
    return () => {
      cancelled = true;
      for (const unsub of unsubs) unsub();
    };
  }, [push, refreshCatalog]);

  // Low-frequency background status refresh while a server may be running or
  // recovered (default 8s, configurable 5-60s in settings).
  useEffect(() => {
    const intervalSecs = settings?.statusCheckIntervalSecs ?? 8;
    const timer = window.setInterval(() => {
      const hasActive = profiles.some(
        ({ status }) =>
          status.state === 'running' ||
          status.state === 'starting' ||
          status.state === 'stopping' ||
          status.pid !== null,
      );
      if (!hasActive) return;
      void refreshProfiles();
    }, Math.max(5, intervalSecs) * 1000);
    return () => window.clearInterval(timer);
  }, [profiles, refreshProfiles, settings?.statusCheckIntervalSecs]);

  const onboardingDone =
    environment !== null && settings !== null && settings.onboardingCompleted;

  const selectProfile = useCallback(
    async (id: string) => {
      setSelectedId(id);
      setRoute({ page: 'profile' });
      try {
        await api.setSelectedProfile(id);
      } catch {
        /* non-fatal */
      }
    },
    [],
  );

  const createProfile = useCallback(async () => {
    setShowCreate(true);
  }, []);

  const onProfileSaved = useCallback(
    async (p: Profile) => {
      setShowCreate(false);
      setEditing(null);
      await refreshAll();
      setSelectedId(p.id);
      setRoute({ page: 'profile' });
      push('success', `配置「${p.name}」已保存`);
      await api.setSelectedProfile(p.id).catch(() => undefined);
    },
    [push, refreshAll],
  );

  const onProfileDeleted = useCallback(async () => {
    await refreshAll();
    try {
      const remaining = await api.listProfiles();
      setSelectedId((prev) =>
        remaining.some((p) => p.profile.id === prev)
          ? prev
          : (remaining[0]?.profile.id ?? null),
      );
    } catch {
      setSelectedId(null);
    }
  }, [refreshAll]);

  const duplicateProfile = useCallback(
    async (id: string) => {
      try {
        const copy = await api.duplicateProfile(id);
        await refreshAll();
        setSelectedId(copy.id);
        push('success', `已复制配置「${copy.name}」`);
      } catch (e) {
        const err = toAppError(e);
        push('error', `${err.message}${err.suggestion ? `（${err.suggestion}）` : ''}`);
      }
    },
    [push, refreshAll],
  );

  const filtered = useMemo(() => {
    const kw = search.trim().toLowerCase();
    let list = profiles.filter(
      ({ profile }) =>
        !kw ||
        profile.name.toLowerCase().includes(kw) ||
        profile.description.toLowerCase().includes(kw) ||
        profile.serverVersion.toLowerCase().includes(kw) ||
        profile.dataPath.toLowerCase().includes(kw),
    );
    list = [...list].sort((a, b) => {
      if (sortBy === 'name') return a.profile.name.localeCompare(b.profile.name, 'zh-CN');
      if (sortBy === 'port') return a.profile.apiPort - b.profile.apiPort;
      const order: Record<string, number> = {
        running: 0,
        starting: 1,
        stopping: 2,
        abnormal: 3,
        notInstalled: 4,
        stopped: 5,
        configError: 6,
      };
      return (order[a.status.state] ?? 9) - (order[b.status.state] ?? 9);
    });
    return list;
  }, [profiles, search, sortBy]);

  const selectedEntry = useMemo(
    () => profiles.find((p) => p.profile.id === selectedId) ?? null,
    [profiles, selectedId],
  );

  const handleFinishExit = useCallback(
    async (stopServer: boolean) => {
      setExitBusy(true);
      try {
        await api.finishExit(stopServer);
      } catch (e) {
        push('error', toAppError(e).message);
        setExitBusy(false);
        setExitConfirm(false);
      }
    },
    [push],
  );

  if (booting) {
    return (
      <div className="onboarding">
        <div className="onboarding-card" style={{ textAlign: 'center' }}>
          <div className="spinner" style={{ width: 22, height: 22 }} />
          <p style={{ marginTop: 10 }}>正在加载 MinIO Desktop…</p>
        </div>
      </div>
    );
  }

  if (bootError) {
    return (
      <div className="onboarding">
        <div className="onboarding-card">
          <h1 className="page-title">应用初始化失败</h1>
          <div className="alert error" style={{ marginTop: 12 }}>
            <div>{bootError}</div>
          </div>
          <div className="toolbar">
            <button className="btn primary" onClick={() => window.location.reload()}>
              重新加载
            </button>
          </div>
        </div>
      </div>
    );
  }

  if (!onboardingDone && environment && settings) {
    return (
      <>
        <Onboarding
          environment={environment}
          catalog={catalog}
          templates={templates}
          downloads={downloads}
          onToast={push}
          onCompleted={async () => {
            await refreshAll();
          }}
        />
        <ToastStack toasts={toasts} onDismiss={dismiss} />
      </>
    );
  }

  const runningEntry = profiles.find((p) => p.status.state === 'running');

  return (
    <div className="app-shell" data-testid="app-shell">
      <header className="titlebar">
        <div className="titlebar-title">
          <StatusDot state={runningEntry ? 'running' : 'stopped'} />
          MinIO Desktop
        </div>
        <div className="titlebar-actions">
          <button
            className="btn ghost small"
            onClick={() => setShowHelp(true)}
            data-testid="open-help"
          >
            帮助
          </button>
          <button
            className="btn ghost small"
            onClick={() => setRoute({ page: 'settings' })}
            data-testid="open-settings"
          >
            设置
          </button>
        </div>
      </header>

      <div className="main-area">
        <aside className="sidebar">
          <div className="sidebar-section-title">
            <span>配置方案</span>
            <button
              className="btn-icon"
              title="新建配置"
              onClick={createProfile}
              data-testid="new-profile"
              aria-label="新建配置"
            >
              ＋
            </button>
          </div>

          <div style={{ display: 'flex', gap: 6 }}>
            <input
              className="input"
              placeholder="搜索配置…"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              data-testid="profile-search"
            />
            <select
              className="select"
              style={{ width: 78 }}
              value={sortBy}
              onChange={(e) => setSortBy(e.target.value as 'name' | 'state' | 'port')}
              data-testid="profile-sort"
              aria-label="排序方式"
            >
              <option value="name">名称</option>
              <option value="state">状态</option>
              <option value="port">端口</option>
            </select>
          </div>

          <div className="profile-list" data-testid="profile-list">
            {filtered.length === 0 && (
              <div className="form-hint" style={{ padding: '8px 10px' }}>
                {profiles.length === 0 ? '还没有配置，点击右上角 ＋ 新建' : '没有匹配的配置'}
              </div>
            )}
            {filtered.map(({ profile, status }) => (
              <button
                key={profile.id}
                className={`profile-item ${selectedId === profile.id && route.page === 'profile' ? 'selected' : ''}`}
                onClick={() => void selectProfile(profile.id)}
                data-testid={`profile-item-${profile.name}`}
              >
                <span className="profile-item-top">
                  <StatusDot state={status.state} />
                  <span className="profile-name">{profile.name}</span>
                  <span
                    className={`badge ${
                      status.state === 'running'
                        ? 'ok'
                        : status.state === 'abnormal'
                          ? 'bad'
                          : status.state === 'starting' || status.state === 'stopping'
                            ? 'busy'
                            : 'idle'
                    }`}
                    style={{ fontSize: 10 }}
                  >
                    {STATE_LABELS[status.state]}
                  </span>
                </span>
                <span className="profile-meta">
                  API :{profile.apiPort} · {profile.serverVersion.replace('RELEASE.', '')}
                </span>
                <span className="profile-meta">
                  {status.state === 'running'
                    ? `已运行 ${formatUptime(status.startedAt)}`
                    : status.lastExitAt
                      ? `最近退出 ${formatDateTime(status.lastExitAt)}`
                      : profile.dataPath}
                </span>
              </button>
            ))}
          </div>

          <button
            className="btn"
            onClick={createProfile}
            data-testid="new-profile-sidebar"
            style={{ marginTop: 4 }}
          >
            ＋ 新建配置
          </button>

          <div className="nav-links">
            <button
              className={`nav-link ${route.page === 'versions' ? 'active' : ''}`}
              onClick={() => setRoute({ page: 'versions' })}
              data-testid="nav-versions"
            >
              Server 版本
              {catalog.some((c) => c.supported && !c.installed) && (
                <span className="badge warn" style={{ marginLeft: 'auto', fontSize: 10 }}>
                  需下载
                </span>
              )}
            </button>
            <button
              className={`nav-link ${route.page === 'settings' ? 'active' : ''}`}
              onClick={() => setRoute({ page: 'settings' })}
              data-testid="nav-settings"
            >
              设置
            </button>
            <button className="nav-link" onClick={() => setShowHelp(true)} data-testid="nav-help">
              帮助
            </button>
          </div>
        </aside>

        <main className="content">
          {route.page === 'profile' && (
            <>
              {selectedEntry ? (
                <ProfileDetail
                  key={selectedEntry.profile.id}
                  profile={selectedEntry.profile}
                  status={selectedEntry.status}
                  liveLogs={liveLogs[selectedEntry.profile.id] ?? []}
                  onClearLiveLogs={() =>
                    setLiveLogs((prev) => ({ ...prev, [selectedEntry.profile.id]: [] }))
                  }
                  onRefresh={async () => {
                    await refreshProfiles();
                    await refreshAll();
                  }}
                  onEdit={() => setEditing(selectedEntry.profile)}
                  onDeleted={onProfileDeleted}
                  onToast={push}
                  onDuplicate={() => void duplicateProfile(selectedEntry.profile.id)}
                />
              ) : profiles.length === 0 ? (
                <div className="empty-state" data-testid="empty-no-profiles">
                  <h3>还没有任何配置</h3>
                  <p>创建第一套 MinIO 配置，指定数据目录、端口和访问凭证后即可一键启动。</p>
                  <button className="btn primary" onClick={createProfile} data-testid="empty-create-profile">
                    ＋ 新建配置
                  </button>
                </div>
              ) : (
                <div className="empty-state">
                  <h3>请选择一个配置</h3>
                  <p>在左侧列表中选择配置以查看状态与日志。</p>
                </div>
              )}
            </>
          )}
          {route.page === 'versions' && (
            <VersionsPage
              catalog={catalog}
              installed={installed}
              downloads={downloads}
              onChanged={async () => {
                await refreshCatalog();
                await refreshProfiles();
              }}
              onToast={push}
            />
          )}
          {route.page === 'settings' && settings && (
            <SettingsPage
              settings={settings}
              profiles={profiles.map((p) => p.profile)}
              environment={environment}
              onSaved={(s) => {
                setSettings(s);
                void refreshProfiles();
              }}
              onToast={push}
            />
          )}
        </main>
      </div>

      {showCreate && (
        <Modal
          title="新建配置"
          wide
          onClose={() => setShowCreate(false)}
          testId="create-profile-modal"
        >
          <ProfileForm
            profile={null}
            templates={templates}
            catalog={catalog}
            onSaved={(p) => void onProfileSaved(p)}
            onCancel={() => setShowCreate(false)}
          />
        </Modal>
      )}

      {editing && (
        <Modal
          title={`编辑配置：${editing.name}`}
          wide
          onClose={() => setEditing(null)}
          testId="edit-profile-modal"
        >
          <ProfileForm
            profile={editing}
            templates={templates}
            catalog={catalog}
            onSaved={(p) => void onProfileSaved(p)}
            onCancel={() => setEditing(null)}
          />
        </Modal>
      )}

      {exitConfirm && (
        <Modal
          title="MinIO Server 正在运行"
          onClose={() => {
            if (!exitBusy) setExitConfirm(false);
          }}
          testId="exit-confirm-dialog"
        >
          <p>退出应用时，正在运行的 MinIO Server 要如何处理？</p>
          <p className="form-hint">
            选择「保持运行并退出」后，Server 会在后台继续运行，下次打开应用会自动恢复识别；
            可在「设置」中更改默认退出行为。
          </p>
          <div className="toolbar">
            <button
              className="btn primary"
              disabled={exitBusy}
              onClick={() => void handleFinishExit(false)}
              data-testid="exit-keep-server"
            >
              {exitBusy && <span className="spinner" />}
              保持运行并退出
            </button>
            <button
              className="btn danger"
              disabled={exitBusy}
              onClick={() => void handleFinishExit(true)}
              data-testid="exit-stop-server"
            >
              停止 Server 并退出
            </button>
            <button
              className="btn"
              disabled={exitBusy}
              onClick={() => setExitConfirm(false)}
              data-testid="exit-cancel"
            >
              取消
            </button>
          </div>
        </Modal>
      )}

      {showHelp && (
        <Modal title="帮助与快捷键" onClose={() => setShowHelp(false)} testId="help-modal">
          <div className="kv-grid">
            <div className="kv-key">配置管理</div>
            <div className="kv-value">
              左侧列表可搜索、排序、切换配置；点击配置进入详情页可启动/停止/重启、查看日志与诊断。
            </div>
            <div className="kv-key">多配置隔离</div>
            <div className="kv-value">
              每套配置拥有独立的数据目录、端口和凭证；MVP 为单实例模式，同一时间只运行一套配置。
            </div>
            <div className="kv-key">安全</div>
            <div className="kv-value">
              Root 密码保存在 macOS Keychain；默认监听 127.0.0.1；删除配置不会删除数据目录。
            </div>
            <div className="kv-key">Server 版本</div>
            <div className="kv-value">
              在「Server 版本」页面下载、校验、查看来源与架构；应用使用自己管理目录中的二进制，不依赖 PATH。
            </div>
            <div className="kv-key">日志</div>
            <div className="kv-value">
              实时日志支持搜索、按级别筛选、暂停自动滚动、复制与导出；历史日志自动轮转与清理。
            </div>
            <div className="kv-key">数据目录</div>
            <div className="kv-value">默认位于用户选择的目录；应用不会在配置删除时删除对象数据。</div>
          </div>
        </Modal>
      )}

      <ToastStack toasts={toasts} onDismiss={dismiss} />
    </div>
  );
}
