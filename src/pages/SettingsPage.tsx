import { useCallback, useEffect, useState } from 'react';
import { api, toAppError } from '../api/ipc';
import type { AppSettings, EnvironmentInfo, Profile } from '../types';

export function SettingsPage({
  settings,
  profiles,
  environment,
  onSaved,
  onToast,
}: {
  settings: AppSettings;
  profiles: Profile[];
  environment: EnvironmentInfo | null;
  onSaved: (s: AppSettings) => void;
  onToast: (kind: 'info' | 'error' | 'success', text: string) => void;
}) {
  const [draft, setDraft] = useState<AppSettings>(settings);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setDraft(settings);
  }, [settings]);

  const update = <K extends keyof AppSettings>(key: K, value: AppSettings[K]) => {
    setDraft((prev) => ({ ...prev, [key]: value }));
  };

  const save = useCallback(async () => {
    setSaving(true);
    try {
      const updated = await api.updateSettings(draft);
      onSaved(updated);
      onToast('success', '设置已保存');
    } catch (e) {
      const err = toAppError(e);
      onToast('error', `${err.message}${err.suggestion ? `（${err.suggestion}）` : ''}`);
    } finally {
      setSaving(false);
    }
  }, [draft, onSaved, onToast]);

  const dirty = JSON.stringify(draft) !== JSON.stringify(settings);

  return (
    <div data-testid="settings-page">
      <div className="page-header">
        <div>
          <h1 className="page-title">设置</h1>
          <p className="page-subtitle">应用行为、系统集成与日志策略</p>
        </div>
        <button className="btn primary" onClick={save} disabled={saving || !dirty} data-testid="save-settings">
          {saving && <span className="spinner" />}
          {dirty ? '保存设置' : '已保存'}
        </button>
      </div>

      <div className="card">
        <div className="card-title">默认配置</div>
        <div className="form-grid">
          <div className="form-field">
            <label className="form-label" htmlFor="set-default-profile">
              应用默认选中的配置
            </label>
            <select
              id="set-default-profile"
              className="select"
              value={draft.defaultProfileId ?? ''}
              onChange={(e) => update('defaultProfileId', e.target.value || null)}
              data-testid="settings-default-profile"
            >
              <option value="">未设置</option>
              {profiles.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                  {p.autoStart ? '（开启自动启动）' : ''}
                </option>
              ))}
            </select>
            <span className="form-hint">
              应用启动后默认选中的配置；若已开启「隐藏窗口并显示菜单栏图标」，应用打开时将自动启动该配置并在菜单栏常驻，不显示主界面。
            </span>
          </div>
        </div>
      </div>

      <div className="card">
        <div className="card-title">退出与窗口行为</div>
        <div className="form-grid">
          <div className="form-field">
            <label className="form-label" htmlFor="set-exit">
              退出应用时，如果 MinIO Server 正在运行
            </label>
            <select
              id="set-exit"
              className="select"
              value={draft.exitBehavior}
              onChange={(e) => update('exitBehavior', e.target.value as AppSettings['exitBehavior'])}
              data-testid="settings-exit-behavior"
            >
              <option value="ask">每次询问我</option>
              <option value="stop">先停止 Server 再退出</option>
              <option value="keep">保持 Server 继续运行</option>
            </select>
            <span className="form-hint">
              选择「保持运行」时，MinIO Server 会在后台继续运行，下次打开应用会自动恢复识别。
            </span>
          </div>
          <div className="form-field">
            <label className="form-label" htmlFor="set-close">
              关闭主窗口时
            </label>
            <select
              id="set-close"
              className="select"
              value={draft.closeWindowBehavior}
              onChange={(e) =>
                update('closeWindowBehavior', e.target.value as AppSettings['closeWindowBehavior'])
              }
              data-testid="settings-close-behavior"
            >
              <option value="hide">隐藏窗口（应用与 Server 继续运行）</option>
              <option value="hideWithTray">
                隐藏窗口并显示菜单栏图标（不显示 Dock 图标）
              </option>
              <option value="quit">退出应用</option>
            </select>
            <span className="form-hint">
              选择「隐藏窗口并显示菜单栏图标」后，菜单栏将一直保留 MinIO
              图标（打开主界面时也不会隐藏）；关闭主窗口将隐藏 Dock 图标，点击菜单栏图标可「打开主窗体」或「退出」；若已设置默认配置，应用下次打开时将直接自动启动默认配置并仅显示菜单栏图标。
            </span>
          </div>
        </div>
      </div>

      <div className="card">
        <div className="card-title">系统集成</div>
        <label className="checkbox-row" style={{ marginBottom: 8 }}>
          <input
            type="checkbox"
            checked={draft.loginStart}
            onChange={(e) => update('loginStart', e.target.checked)}
            data-testid="settings-login-start"
          />
          登录 macOS 时启动本应用
        </label>
        <div className="form-hint" style={{ marginLeft: 23, marginBottom: 12 }}>
          这是「启动桌面应用」的独立选项，不等于启动 MinIO Server；是否随应用自动启动服务请在每个配置的「自动启动」中设置。
          {environment && !environment.loginStartRegistered && draft.loginStart && (
            <div style={{ marginTop: 4 }}>
              提示：开发构建不会写入登录项，正式安装到「应用程序」后生效。
            </div>
          )}
        </div>
        <label className="checkbox-row">
          <input
            type="checkbox"
            checked={draft.notificationsEnabled}
            onChange={(e) => update('notificationsEnabled', e.target.checked)}
            data-testid="settings-notifications"
          />
          显示 macOS 通知（启动成功、启动失败、异常退出）
        </label>
      </div>

      <div className="card">
        <div className="card-title">日志与状态检测</div>
        <div className="form-grid">
          <div className="form-field">
            <label className="form-label" htmlFor="set-retention">
              日志保留天数（1 - 365）
            </label>
            <input
              id="set-retention"
              type="number"
              min={1}
              max={365}
              className="input"
              value={draft.logRetentionDays}
              onChange={(e) => update('logRetentionDays', Number.isNaN(Number(e.target.value)) ? 0 : Number(e.target.value))}
              data-testid="settings-log-retention"
            />
            <span className="form-hint">超过保留天数的历史日志将在应用启动时清理</span>
          </div>
          <div className="form-field">
            <label className="form-label" htmlFor="set-interval">
              后台状态检测间隔（5 - 60 秒）
            </label>
            <input
              id="set-interval"
              type="number"
              min={5}
              max={60}
              className="input"
              value={draft.statusCheckIntervalSecs}
              onChange={(e) =>
                update(
                  'statusCheckIntervalSecs',
                  Number.isNaN(Number(e.target.value)) ? 0 : Number(e.target.value),
                )
              }
              data-testid="settings-status-interval"
            />
            <span className="form-hint">低频检测，避免空闲时持续占用 CPU</span>
          </div>
        </div>
      </div>

      {environment && (
        <div className="card">
          <div className="card-title">环境信息</div>
          <div className="env-row">
            <span className="env-key">macOS 版本</span>
            <span>
              {environment.osVersion}
              {!environment.osSupported && (
                <span className="badge bad" style={{ marginLeft: 8 }}>
                  低于最低要求 {environment.minimumMacos}
                </span>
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
              {environment.appDataDir}
              {environment.appDataDirWritable ? '（可读写）' : '（不可写）'}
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
          <div className="env-row">
            <span className="env-key">登录时启动</span>
            <span>{environment.loginStartRegistered ? '已注册' : '未注册'}</span>
          </div>
        </div>
      )}
    </div>
  );
}
