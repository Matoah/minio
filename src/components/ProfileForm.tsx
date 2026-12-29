import { useCallback, useEffect, useMemo, useState } from 'react';
import { api, toAppError } from '../api/ipc';
import type {
  AppError,
  CatalogEntry,
  Profile,
  ProfileInput,
  ProfileTemplate,
  ValidationReport,
} from '../types';
import { formatBytes, isLoopback, validatePasswordStrength } from '../lib/format';
import { CheckList } from './ui';

const DEFAULT_INPUT: ProfileInput = {
  name: '',
  description: '',
  serverVersion: '',
  dataPath: '',
  apiAddress: '127.0.0.1',
  apiPort: 9000,
  consoleAddress: '127.0.0.1',
  consolePort: 9001,
  rootUser: 'minioadmin',
  rootPassword: '',
  extraArgs: [],
  envVars: {},
  autoStart: false,
};

function fromProfile(p: Profile): ProfileInput {
  return {
    name: p.name,
    description: p.description,
    serverVersion: p.serverVersion,
    dataPath: p.dataPath,
    apiAddress: p.apiAddress,
    apiPort: p.apiPort,
    consoleAddress: p.consoleAddress,
    consolePort: p.consolePort,
    rootUser: p.rootUser,
    rootPassword: '',
    extraArgs: p.extraArgs,
    envVars: p.envVars,
    autoStart: p.autoStart,
  };
}

export function ProfileForm({
  profile,
  templates,
  catalog,
  onSaved,
  onCancel,
}: {
  profile: Profile | null;
  templates: ProfileTemplate[];
  catalog: CatalogEntry[];
  onSaved: (p: Profile) => void;
  onCancel: () => void;
}) {
  const [input, setInput] = useState<ProfileInput>(() =>
    profile ? fromProfile(profile) : { ...DEFAULT_INPUT },
  );
  const [report, setReport] = useState<ValidationReport | null>(null);
  const [validating, setValidating] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<AppError | null>(null);
  const [showPassword, setShowPassword] = useState(false);
  const [extraArgsText, setExtraArgsText] = useState(
    (profile?.extraArgs ?? []).join('\n'),
  );
  const [envText, setEnvText] = useState(
    Object.entries(profile?.envVars ?? {})
      .map(([k, v]) => `${k}=${v}`)
      .join('\n'),
  );
  const [space, setSpace] = useState<number | null>(null);
  const isEdit = profile !== null;

  const sortedCatalog = useMemo(
    () =>
      [...catalog].sort((a, b) => {
        if (a.retired !== b.retired) return a.retired ? 1 : -1;
        return a.installed === b.installed ? 0 : a.installed ? -1 : 1;
      }),
    [catalog],
  );

  // Default server version to the first installed (or first supported) entry.
  useEffect(() => {
    if (isEdit || input.serverVersion || sortedCatalog.length === 0) return;
    const preferred =
      sortedCatalog.find((c) => c.installed && c.supported) ??
      sortedCatalog.find((c) => c.supported);
    if (preferred) {
      setInput((prev) => ({ ...prev, serverVersion: preferred.version }));
    }
  }, [isEdit, input.serverVersion, sortedCatalog]);

  // When creating, pick the first template's ports by default.
  useEffect(() => {
    if (isEdit || templates.length === 0) return;
    setInput((prev) => ({
      ...prev,
      apiAddress: templates[0].apiAddress,
      apiPort: templates[0].apiPort,
      consoleAddress: templates[0].consoleAddress,
      consolePort: templates[0].consolePort,
    }));
  }, [isEdit, templates]);

  // Parse extra args / env text whenever the dialog opens in edit mode.
  const parseExtraArgs = (text: string): string[] =>
    text
      .split('\n')
      .map((l) => l.trim())
      .filter((l) => l.length > 0);

  const parseEnv = (text: string): Record<string, string> => {
    const out: Record<string, string> = {};
    for (const line of text.split('\n')) {
      const trimmed = line.trim();
      if (!trimmed) continue;
      const idx = trimmed.indexOf('=');
      if (idx <= 0) {
        out[trimmed] = '';
      } else {
        out[trimmed.slice(0, idx).trim()] = trimmed.slice(idx + 1);
      }
    }
    return out;
  };

  const buildInput = useCallback((): ProfileInput => {
    return {
      ...input,
      extraArgs: parseExtraArgs(extraArgsText),
      envVars: parseEnv(envText),
      rootPassword: input.rootPassword ? input.rootPassword : null,
    };
  }, [input, extraArgsText, envText]);

  // Auto-validate on input changes (debounced).
  useEffect(() => {
    let cancelled = false;
    setValidating(true);
    const handle = window.setTimeout(async () => {
      try {
        const r = await api.validateProfileInput(buildInput(), profile?.id ?? null);
        if (!cancelled) setReport(r);
      } catch (e) {
        if (!cancelled) setError(toAppError(e));
      } finally {
        if (!cancelled) setValidating(false);
      }
    }, 350);
    return () => {
      cancelled = true;
      window.clearTimeout(handle);
    };
  }, [buildInput, profile?.id]);

  // Disk space for the data dir
  useEffect(() => {
    let cancelled = false;
    if (!input.dataPath.trim()) {
      setSpace(null);
      return;
    }
    api
      .availableSpace(input.dataPath)
      .then((v) => {
        if (!cancelled) setSpace(v);
      })
      .catch(() => {
        if (!cancelled) setSpace(null);
      });
    return () => {
      cancelled = true;
    };
  }, [input.dataPath]);

  const update = <K extends keyof ProfileInput>(key: K, value: ProfileInput[K]) => {
    setInput((prev) => ({ ...prev, [key]: value }));
    setError(null);
  };

  const submit = async () => {
    setError(null);
    setSaving(true);
    try {
      const payload = buildInput();
      const saved = isEdit && profile
        ? await api.updateProfile(profile.id, payload)
        : await api.createProfile(payload);
      onSaved(saved);
    } catch (e) {
      setError(toAppError(e));
    } finally {
      setSaving(false);
    }
  };

  const applyTemplate = (t: ProfileTemplate) => {
    setInput((prev) => ({
      ...prev,
      apiAddress: t.apiAddress,
      apiPort: t.apiPort,
      consoleAddress: t.consoleAddress,
      consolePort: t.consolePort,
    }));
  };

  const lanRisk =
    !isLoopback(input.apiAddress) || !isLoopback(input.consoleAddress);
  const pwStrength = validatePasswordStrength(input.rootPassword || '');
  const passwordStored = isEdit && !input.rootPassword;

  const findCheck = (id: string, severity?: string) =>
    report?.checks.find((c) => c.id === id && (!severity || c.severity === severity));

  const fieldClass = (...ids: string[]) => {
    if (!report) return 'input';
    const bad = report.checks.some(
      (c) => ids.includes(c.id) && c.severity === 'error',
    );
    return bad ? 'input invalid' : 'input';
  };

  return (
    <div data-testid="profile-form">
      <div className="section-title">基本信息</div>
      <div className="form-grid">
        <div className="form-field">
          <label className="form-label" htmlFor="pf-name">
            配置名称 <span style={{ color: 'var(--bad)' }}>*</span>
          </label>
          <input
            id="pf-name"
            className={fieldClass('name', 'name_duplicate')}
            value={input.name}
            onChange={(e) => update('name', e.target.value)}
            placeholder="例如：本地开发"
            data-testid="input-name"
          />
          <span className="form-hint">用于在列表和日志中识别这套配置，名称需唯一</span>
        </div>
        <div className="form-field">
          <label className="form-label" htmlFor="pf-desc">
            配置描述
          </label>
          <input
            id="pf-desc"
            className="input"
            value={input.description}
            onChange={(e) => update('description', e.target.value)}
            placeholder="可选，说明用途"
            data-testid="input-description"
          />
        </div>
        <div className="form-field span-2">
          <label className="form-label" htmlFor="pf-version">
            Server 版本 <span style={{ color: 'var(--bad)' }}>*</span>
          </label>
          <select
            id="pf-version"
            className={`select ${report && findCheck('server_version', 'error') ? 'invalid' : ''}`}
            value={input.serverVersion}
            onChange={(e) => update('serverVersion', e.target.value)}
            data-testid="select-version"
          >
            {!input.serverVersion && <option value="">请选择 Server 版本</option>}
            {sortedCatalog.map((c) => (
              <option key={c.version} value={c.version} disabled={!c.supported}>
                {c.version}
                {c.retired
                  ? '（已停用：商业 AIStor 版，需许可证）'
                  : c.installed
                    ? '（已安装）'
                    : '（未安装，需先下载）'}
              </option>
            ))}
          </select>
          <span className="form-hint">
            应用会在受控目录中管理该版本的二进制，不依赖系统 PATH
          </span>
        </div>
      </div>

      <div className="section-title">存储设置</div>
      <div className="form-grid">
        <div className="form-field span-2">
          <label className="form-label" htmlFor="pf-data">
            数据目录 <span style={{ color: 'var(--bad)' }}>*</span>
          </label>
          <input
            id="pf-data"
            className={fieldClass('data_path', 'data_path_conflict')}
            value={input.dataPath}
            onChange={(e) => update('dataPath', e.target.value)}
            placeholder="~/MinIO-Data/开发环境"
            data-testid="input-data-path"
          />
          <span className="form-hint">
            对象数据存放目录，与 Server 二进制分离；不同配置应使用不同目录
          </span>
        </div>
        {space !== null && (
          <div className="form-field span-2">
            <span className="form-hint">所在磁盘可用空间：{formatBytes(space)}</span>
          </div>
        )}
      </div>

      <div className="section-title">网络设置</div>
      {templates.length > 0 && !isEdit && (
        <div className="toolbar" style={{ marginTop: 0, marginBottom: 10 }}>
          {templates.map((t) => (
            <button
              key={t.id}
              type="button"
              className="btn small"
              onClick={() => applyTemplate(t)}
              title={t.description}
            >
              模板：{t.name}（{t.apiPort}/{t.consolePort}）
            </button>
          ))}
        </div>
      )}
      <div className="form-grid">
        <div className="form-field">
          <label className="form-label" htmlFor="pf-api-addr">
            API 监听地址
          </label>
          <input
            id="pf-api-addr"
            className={fieldClass('api_address')}
            value={input.apiAddress}
            onChange={(e) => update('apiAddress', e.target.value)}
            data-testid="input-api-address"
          />
        </div>
        <div className="form-field">
          <label className="form-label" htmlFor="pf-api-port">
            API 端口
          </label>
          <input
            id="pf-api-port"
            type="number"
            min={1}
            max={65535}
            className={fieldClass('api_address', 'api_port')}
            value={input.apiPort}
            onChange={(e) => update('apiPort', Number(e.target.value) || 0)}
            data-testid="input-api-port"
          />
        </div>
        <div className="form-field">
          <label className="form-label" htmlFor="pf-console-addr">
            Console 监听地址
          </label>
          <input
            id="pf-console-addr"
            className={fieldClass('console_address')}
            value={input.consoleAddress}
            onChange={(e) => update('consoleAddress', e.target.value)}
            data-testid="input-console-address"
          />
        </div>
        <div className="form-field">
          <label className="form-label" htmlFor="pf-console-port">
            Console 端口
          </label>
          <input
            id="pf-console-port"
            type="number"
            min={1}
            max={65535}
            className={fieldClass('console_address', 'console_port')}
            value={input.consolePort}
            onChange={(e) => update('consolePort', Number(e.target.value) || 0)}
            data-testid="input-console-port"
          />
        </div>
      </div>
      {lanRisk && (
        <div className="alert warning" style={{ marginTop: 10 }} data-testid="lan-warning">
          <div>
            <strong>局域网暴露风险：</strong>
            当前监听地址不是 127.0.0.1，局域网内其他设备可能访问该服务。
            请确认网络环境可信、使用强密码，并注意防火墙设置（应用不会自动开放防火墙端口）。
          </div>
        </div>
      )}

      <div className="section-title">身份认证</div>
      <div className="form-grid">
        <div className="form-field">
          <label className="form-label" htmlFor="pf-user">
            Root 用户名 <span style={{ color: 'var(--bad)' }}>*</span>
          </label>
          <input
            id="pf-user"
            className={fieldClass('root_user')}
            value={input.rootUser}
            onChange={(e) => update('rootUser', e.target.value)}
            data-testid="input-root-user"
          />
        </div>
        <div className="form-field">
          <label className="form-label" htmlFor="pf-pass">
            Root 密码 <span style={{ color: 'var(--bad)' }}>*</span>
          </label>
          <div className="input-with-button">
            <input
              id="pf-pass"
              type={showPassword ? 'text' : 'password'}
              className={fieldClass('root_password')}
              value={input.rootPassword ?? ''}
              onChange={(e) => update('rootPassword', e.target.value)}
              placeholder={passwordStored ? '已保存在安全存储，留空表示不修改' : '至少 8 位'}
              autoComplete="new-password"
              data-testid="input-root-password"
            />
            <button
              type="button"
              className="btn small"
              onClick={() => setShowPassword((v) => !v)}
              data-testid="toggle-password"
            >
              {showPassword ? '隐藏' : '显示'}
            </button>
          </div>
          <span className="form-hint">
            {passwordStored
              ? '密码保存在 macOS Keychain，不写入配置文件；如需修改请重新输入'
              : input.rootPassword
                ? `密码强度：${pwStrength.label}`
                : '密码将存入 macOS Keychain，日志与配置文件中不会出现明文'}
          </span>
        </div>
      </div>

      <div className="section-title">高级设置</div>
      <div className="form-grid">
        <div className="form-field">
          <label className="form-label" htmlFor="pf-args">
            额外启动参数（每行一个）
          </label>
          <textarea
            id="pf-args"
            className="textarea"
            value={extraArgsText}
            onChange={(e) => setExtraArgsText(e.target.value)}
            placeholder={`例如：\n--quiet\n--browser`}
            data-testid="input-extra-args"
          />
          <span className="form-hint">
            以参数数组形式安全传递（不经过 shell），请确认参数与所选版本兼容
          </span>
        </div>
        <div className="form-field">
          <label className="form-label" htmlFor="pf-env">
            环境变量（KEY=VALUE，每行一个）
          </label>
          <textarea
            id="pf-env"
            className="textarea"
            value={envText}
            onChange={(e) => setEnvText(e.target.value)}
            placeholder={`例如：\nMINIO_BROWSER=on`}
            data-testid="input-env-vars"
          />
          <span className="form-hint">
            仅支持以 MINIO_ 开头的环境变量；凭证请使用上方 Root 用户名与密码
          </span>
        </div>
        <div className="form-field span-2">
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={input.autoStart}
              onChange={(e) => update('autoStart', e.target.checked)}
              data-testid="input-auto-start"
            />
            应用启动时自动启动该配置的 MinIO Server
          </label>
          <span className="form-hint">
            与「登录时启动应用」是两个独立选项：需先开启登录启动，并可在设置中指定默认配置
          </span>
        </div>
      </div>

      {report && (
        <div style={{ marginTop: 14 }}>
          <div className="form-label" style={{ marginBottom: 6 }}>
            配置校验 {validating ? '（检查中…）' : report.ok ? '（通过）' : '（有待处理项）'}
          </div>
          <CheckList checks={report.checks} />
        </div>
      )}

      {error && (
        <div className="alert error" style={{ marginTop: 12 }} data-testid="form-error">
          <div>
            <div>{error.message}</div>
            {error.suggestion && <div style={{ marginTop: 4 }}>建议：{error.suggestion}</div>}
          </div>
        </div>
      )}

      <div className="toolbar">
        <button
          className="btn primary"
          onClick={submit}
          disabled={saving || validating || (report ? !report.ok : true)}
          data-testid="save-profile"
        >
          {saving && <span className="spinner" />}
          {isEdit ? '保存修改' : '创建配置'}
        </button>
        <button className="btn" onClick={onCancel} disabled={saving}>
          取消
        </button>
        {report && !report.ok && (
          <span className="form-hint">请先处理标记为 ✕ 的校验项后再保存</span>
        )}
      </div>
    </div>
  );
}
