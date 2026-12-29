import { useCallback, useEffect, useState } from 'react';
import { api, toAppError } from '../api/ipc';
import type {
  CatalogEntry,
  DownloadProgress,
  EnvironmentInfo,
  Profile,
  ProfileTemplate,
  ValidationReport,
} from '../types';
import { CheckList } from '../components/ui';

const STEPS = ['欢迎', '环境检测', '获取 Server', '创建配置', '检查并启动'];

export function Onboarding({
  environment,
  catalog,
  templates,
  downloads,
  onCompleted,
  onToast,
}: {
  environment: EnvironmentInfo;
  catalog: CatalogEntry[];
  templates: ProfileTemplate[];
  downloads: Record<string, DownloadProgress>;
  onCompleted: () => Promise<void>;
  onToast: (kind: 'info' | 'error' | 'success', text: string) => void;
}) {
  const [step, setStep] = useState(0);
  const [name, setName] = useState('本地开发');
  const [dataPath, setDataPath] = useState('~/MinIO-Data/local-dev');
  const [apiPort, setApiPort] = useState(9000);
  const [consolePort, setConsolePort] = useState(9001);
  const [rootUser, setRootUser] = useState('minioadmin');
  const [rootPassword, setRootPassword] = useState('');
  const [report, setReport] = useState<ValidationReport | null>(null);
  const [profile, setProfile] = useState<Profile | null>(null);
  const [installing, setInstalling] = useState(false);
  const [installError, setInstallError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [starting, setStarting] = useState(false);
  const [started, setStarted] = useState(false);

  const entry = catalog.find((c) => c.supported) ?? catalog[0] ?? null;
  const installed = entry?.installed ?? false;
  const progress = entry ? downloads[entry.version] : undefined;

  // Auto-advance to step 2 (Server) if already installed? Keep manual steps for clarity.
  useEffect(() => {
    if (step === 2 && installed) {
      // Installed already: still show summary with Continue.
      setInstalling(false);
      setInstallError(null);
    }
  }, [step, installed]);

  // Apply first template's ports when landing on the profile step.
  useEffect(() => {
    if (step === 3 && templates.length > 0) {
      setApiPort(templates[0].apiPort);
      setConsolePort(templates[0].consolePort);
    }
  }, [step, templates]);

  const installServer = useCallback(async () => {
    if (!entry) return;
    setInstalling(true);
    setInstallError(null);
    try {
      await api.installServer(entry.version);
    } catch (e) {
      const err = toAppError(e);
      setInstallError(`${err.message}${err.suggestion ? `（${err.suggestion}）` : ''}`);
      setInstalling(false);
    }
  }, [entry]);

  // Stop spinner once the download finishes (done/error phase) and refresh catalog.
  useEffect(() => {
    if (!progress) return;
    if (progress.phase === 'done') {
      setInstalling(false);
      setInstallError(null);
      onToast('success', `${progress.version} 安装完成，校验通过`);
    } else if (progress.phase === 'error') {
      setInstalling(false);
      setInstallError(progress.message);
    }
  }, [progress, onToast]);

  const validate = useCallback(async () => {
    if (!entry) return;
    setChecking(true);
    try {
      const r = await api.validateProfileInput(
        {
          name,
          description: '首次启动引导创建',
          serverVersion: entry.version,
          dataPath,
          apiAddress: '127.0.0.1',
          apiPort,
          consoleAddress: '127.0.0.1',
          consolePort,
          rootUser,
          rootPassword: rootPassword || null,
          extraArgs: [],
          envVars: {},
          autoStart: false,
        },
        profile?.id ?? null,
      );
      setReport(r);
    } catch (e) {
      onToast('error', toAppError(e).message);
    } finally {
      setChecking(false);
    }
  }, [apiPort, consolePort, dataPath, entry, name, onToast, profile, rootPassword, rootUser]);

  // Auto-validate when on step 4.
  useEffect(() => {
    if (step === 4) void validate();
  }, [step, validate]);

  const saveProfile = useCallback(async () => {
    if (!entry) return;
    try {
      const p = await api.createProfile({
        name,
        description: '首次启动引导创建',
        serverVersion: entry.version,
        dataPath,
        apiAddress: '127.0.0.1',
        apiPort,
        consoleAddress: '127.0.0.1',
        consolePort,
        rootUser,
        rootPassword,
        extraArgs: [],
        envVars: {},
        autoStart: false,
      });
      setProfile(p);
      await api.setSelectedProfile(p.id);
      setStep(4);
    } catch (e) {
      const err = toAppError(e);
      onToast('error', `${err.message}${err.suggestion ? `（${err.suggestion}）` : ''}`);
    }
  }, [apiPort, consolePort, dataPath, entry, name, onToast, rootPassword, rootUser]);

  const startNow = useCallback(async () => {
    if (!profile) return;
    setStarting(true);
    try {
      const report = await api.checkProfileStart(profile.id, true);
      if (!report.ok) {
        setReport(report);
        return;
      }
      await api.startProfile(profile.id, true);
      setStarted(true);
      onToast('success', 'MinIO Server 已启动');
    } catch (e) {
      const err = toAppError(e);
      onToast('error', `${err.message}${err.suggestion ? `（${err.suggestion}）` : ''}`);
    } finally {
      setStarting(false);
    }
  }, [onToast, profile]);

  const finish = useCallback(async () => {
    await api.completeOnboarding(true);
    await onCompleted();
  }, [onCompleted]);

  if (started) {
    return (
      <div className="onboarding" data-testid="onboarding">
        <div className="onboarding-card">
          <h1 className="page-title">MinIO Server 已启动 🎉</h1>
          <p className="page-subtitle">你的第一套 MinIO 配置已经就绪。</p>
          <div className="card" style={{ marginTop: 16 }}>
            <div className="kv-grid">
              <div className="kv-key">配置名称</div>
              <div className="kv-value">{profile?.name}</div>
              <div className="kv-key">API Endpoint</div>
              <div className="kv-value mono">http://127.0.0.1:{apiPort}</div>
              <div className="kv-key">Console</div>
              <div className="kv-value mono">http://127.0.0.1:{consolePort}</div>
              <div className="kv-key">数据目录</div>
              <div className="kv-value mono">{dataPath}</div>
              <div className="kv-key">Root 用户名</div>
              <div className="kv-value mono">{rootUser}</div>
            </div>
          </div>
          <div className="toolbar">
            <button
              className="btn primary"
              onClick={() => api.openConsole(profile!.id).catch(() => undefined)}
              data-testid="onboarding-open-console"
            >
              打开 Console
            </button>
            <button className="btn" onClick={finish} data-testid="onboarding-finish">
              进入主界面
            </button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="onboarding" data-testid="onboarding">
      <div className="onboarding-card">
        <div className="steps">
          {STEPS.map((label, idx) => (
            <span
              key={label}
              className={`step-pill ${idx === step ? 'active' : idx < step ? 'done' : ''}`}
            >
              {idx + 1}. {label}
            </span>
          ))}
        </div>

        {step === 0 && (
          <div data-testid="onboarding-step-0">
            <h1 className="page-title">欢迎使用 MinIO Desktop</h1>
            <p className="page-subtitle">
              在 macOS 上以图形界面管理本地 MinIO Server 配置：创建多套独立配置，一键启动、停止、
              重启与查看日志，无需打开终端或安装 Homebrew。
            </p>
            <div className="card" style={{ marginTop: 16 }}>
              <div className="kv-grid">
                <div className="kv-key">开箱即用</div>
                <div className="kv-value">应用内下载、校验并管理 MinIO Server 二进制</div>
                <div className="kv-key">多配置隔离</div>
                <div className="kv-value">每套配置独立的数据目录、端口与凭证</div>
                <div className="kv-key">安全存储</div>
                <div className="kv-value">Root 密码保存在 macOS Keychain，不写入配置文件</div>
                <div className="kv-key">默认仅本机</div>
                <div className="kv-value">默认监听 127.0.0.1，不对外暴露服务</div>
              </div>
            </div>
            <div className="toolbar">
              <button className="btn primary" onClick={() => setStep(1)} data-testid="onboarding-next">
                开始设置
              </button>
            </div>
          </div>
        )}

        {step === 1 && (
          <div data-testid="onboarding-step-1">
            <h1 className="page-title">系统环境检测</h1>
            <p className="page-subtitle">确认当前设备满足运行要求。</p>
            <div className="card" style={{ marginTop: 16 }}>
              <div className="env-row">
                <span className="env-key">macOS 版本</span>
                <span>
                  {environment.osVersion}{' '}
                  {environment.osSupported ? (
                    <span className="badge ok">满足 ≥ {environment.minimumMacos}</span>
                  ) : (
                    <span className="badge bad">低于最低要求 {environment.minimumMacos}</span>
                  )}
                </span>
              </div>
              <div className="env-row">
                <span className="env-key">CPU 架构</span>
                <span className="mono">{environment.architecture}</span>
              </div>
              <div className="env-row">
                <span className="env-key">应用数据目录</span>
                <span className="mono">
                  {environment.appDataDir}{' '}
                  {environment.appDataDirWritable ? (
                    <span className="badge ok">可读写</span>
                  ) : (
                    <span className="badge bad">不可写</span>
                  )}
                </span>
              </div>
              <div className="env-row">
                <span className="env-key">凭证存储</span>
                <span className="mono">
                  {environment.credentialBackend === 'macos-keychain'
                    ? 'macOS Keychain'
                    : environment.credentialBackend}
                </span>
              </div>
            </div>
            {!environment.osSupported && (
              <div className="alert error" style={{ marginTop: 12 }}>
                <div>当前系统低于最低支持版本 macOS 12。可以继续，但可能遇到兼容性问题。</div>
              </div>
            )}
            <div className="toolbar">
              <button className="btn" onClick={() => setStep(0)}>
                返回
              </button>
              <button className="btn primary" onClick={() => setStep(2)} data-testid="onboarding-next">
                下一步
              </button>
            </div>
          </div>
        )}

        {step === 2 && (
          <div data-testid="onboarding-step-2">
            <h1 className="page-title">获取 MinIO Server</h1>
            <p className="page-subtitle">
              应用将从受信任的发行源下载与当前架构（{environment.architecture}）匹配的 MinIO Server，
              并完成完整性校验后安装到应用专属目录。
            </p>
            {entry ? (
              <div className="card" style={{ marginTop: 16 }}>
                <div className="kv-grid">
                  <div className="kv-key">版本</div>
                  <div className="kv-value mono">{entry.version}</div>
                  <div className="kv-key">架构</div>
                  <div className="kv-value mono">{entry.architecture}</div>
                  <div className="kv-key">来源</div>
                  <div className="kv-value">{entry.source}</div>
                  <div className="kv-key">许可</div>
                  <div className="kv-value">{entry.license}</div>
                  <div className="kv-key">SHA-256</div>
                  <div className="kv-value mono">{entry.sha256}</div>
                  <div className="kv-key">安装状态</div>
                  <div className="kv-value">
                    {installed ? (
                      <span className="badge ok">已安装并通过校验</span>
                    ) : (
                      <span className="badge idle">尚未安装</span>
                    )}
                  </div>
                </div>
                {progress && progress.phase === 'downloading' && (
                  <div style={{ marginTop: 12 }}>
                    <div className="form-hint">{progress.message}</div>
                    <div className="progress">
                      <div
                        className="progress-bar"
                        style={{ width: `${progress.percent ?? 6}%` }}
                      />
                    </div>
                  </div>
                )}
                {progress && progress.phase === 'verifying' && (
                  <div style={{ marginTop: 10 }} className="form-hint">
                    正在校验文件完整性与架构…
                  </div>
                )}
                {installError && (
                  <div className="alert error" style={{ marginTop: 10 }} data-testid="onboarding-install-error">
                    <div>
                      <div>安装失败：{installError}</div>
                      <div style={{ marginTop: 6 }}>
                        <button
                          className="btn small primary"
                          onClick={installServer}
                          data-testid="onboarding-retry-install"
                        >
                          重试
                        </button>
                      </div>
                    </div>
                  </div>
                )}
              </div>
            ) : (
              <div className="alert error" style={{ marginTop: 12 }}>
                <div>内置版本清单中没有适用于当前架构的版本，无法继续。</div>
              </div>
            )}
            <div className="toolbar">
              <button className="btn" onClick={() => setStep(1)} disabled={installing}>
                返回
              </button>
              {!installed && entry && (
                <button
                  className="btn primary"
                  onClick={installServer}
                  disabled={installing}
                  data-testid="onboarding-install"
                >
                  {installing && <span className="spinner" />}
                  {installing ? '正在下载并校验…' : '下载并安装 Server'}
                </button>
              )}
              {installed && (
                <button className="btn primary" onClick={() => setStep(3)} data-testid="onboarding-next">
                  下一步
                </button>
              )}
            </div>
          </div>
        )}

        {step === 3 && (
          <div data-testid="onboarding-step-3">
            <h1 className="page-title">创建第一套配置</h1>
            <p className="page-subtitle">填写数据目录、端口与访问凭证，稍后可随时修改。</p>
            <div className="card" style={{ marginTop: 16 }}>
              <div className="form-grid">
                <div className="form-field span-2">
                  <label className="form-label" htmlFor="ob-name">
                    配置名称
                  </label>
                  <input
                    id="ob-name"
                    className="input"
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    data-testid="onboarding-name"
                  />
                </div>
                <div className="form-field span-2">
                  <label className="form-label" htmlFor="ob-data">
                    数据目录
                  </label>
                  <input
                    id="ob-data"
                    className="input"
                    value={dataPath}
                    onChange={(e) => setDataPath(e.target.value)}
                    data-testid="onboarding-data-path"
                  />
                  <span className="form-hint">建议放在用户主目录下；目录不存在时会提示确认创建</span>
                </div>
                <div className="form-field">
                  <label className="form-label" htmlFor="ob-api">
                    API 端口
                  </label>
                  <input
                    id="ob-api"
                    type="number"
                    className="input"
                    value={apiPort}
                    onChange={(e) => setApiPort(Number(e.target.value) || 0)}
                    data-testid="onboarding-api-port"
                  />
                </div>
                <div className="form-field">
                  <label className="form-label" htmlFor="ob-console">
                    Console 端口
                  </label>
                  <input
                    id="ob-console"
                    type="number"
                    className="input"
                    value={consolePort}
                    onChange={(e) => setConsolePort(Number(e.target.value) || 0)}
                    data-testid="onboarding-console-port"
                  />
                </div>
                <div className="form-field">
                  <label className="form-label" htmlFor="ob-user">
                    Root 用户名
                  </label>
                  <input
                    id="ob-user"
                    className="input"
                    value={rootUser}
                    onChange={(e) => setRootUser(e.target.value)}
                    data-testid="onboarding-root-user"
                  />
                </div>
                <div className="form-field">
                  <label className="form-label" htmlFor="ob-pass">
                    Root 密码
                  </label>
                  <input
                    id="ob-pass"
                    type="password"
                    className="input"
                    value={rootPassword}
                    onChange={(e) => setRootPassword(e.target.value)}
                    placeholder="至少 8 位"
                    data-testid="onboarding-root-password"
                  />
                </div>
              </div>
            </div>
            <div className="toolbar">
              <button className="btn" onClick={() => setStep(2)}>
                返回
              </button>
              <button
                className="btn primary"
                onClick={saveProfile}
                disabled={!name.trim() || !dataPath.trim() || !rootUser.trim() || rootPassword.length < 8}
                data-testid="onboarding-create"
              >
                保存并检查配置
              </button>
            </div>
          </div>
        )}

        {step === 4 && (
          <div data-testid="onboarding-step-4">
            <h1 className="page-title">检查配置并启动</h1>
            <p className="page-subtitle">确认启动前检查结果，然后启动你的第一个 MinIO Server。</p>
            <div className="card" style={{ marginTop: 16 }}>
              {checking && !report && <div className="form-hint">正在校验配置…</div>}
              {report && (
                <>
                  <div className={`alert ${report.ok ? 'ok' : 'error'}`} style={{ marginBottom: 10 }}>
                    <div>
                      {report.ok
                        ? report.canCreateDataDir
                          ? '所有检查通过；数据目录尚不存在，启动时将自动创建。'
                          : '所有检查通过，可以启动。'
                        : report.canCreateDataDir
                          ? '数据目录尚不存在，确认创建后将自动创建并启动。'
                          : '存在未通过的检查项，请返回修改。'}
                    </div>
                  </div>
                  <CheckList checks={report.checks} />
                </>
              )}
            </div>
            <div className="toolbar">
              <button className="btn" onClick={() => setStep(3)} disabled={starting}>
                返回修改
              </button>
              <button
                className="btn primary"
                onClick={startNow}
                disabled={starting || !report || (!report.ok && !report.canCreateDataDir)}
                data-testid="onboarding-start"
              >
                {starting && <span className="spinner" />}
                {report?.canCreateDataDir ? '创建目录并启动' : '启动 MinIO Server'}
              </button>
              <button className="btn ghost" onClick={finish} data-testid="onboarding-skip-start">
                稍后再说，先进入主界面
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
