import { useCallback, useEffect, useMemo, useState } from 'react';
import { api, toAppError } from '../api/ipc';
import type { CatalogEntry, DownloadProgress, InstalledServer } from '../types';
import { formatDateTime } from '../lib/format';
import { ConfirmDialog } from '../components/ui';

export function VersionsPage({
  catalog,
  installed,
  downloads,
  onChanged,
  onToast,
}: {
  catalog: CatalogEntry[];
  installed: InstalledServer[];
  downloads: Record<string, DownloadProgress>;
  onChanged: () => Promise<void>;
  onToast: (kind: 'info' | 'error' | 'success', text: string) => void;
}) {
  const [audit, setAudit] = useState<Record<string, string>>({});
  const [auditing, setAuditing] = useState(false);
  const [removeTarget, setRemoveTarget] = useState<InstalledServer | null>(null);
  const [busyVersion, setBusyVersion] = useState<string | null>(null);

  const installedByVersion = useMemo(() => {
    const map = new Map<string, InstalledServer[]>();
    for (const s of installed) {
      const list = map.get(s.version) ?? [];
      list.push(s);
      map.set(s.version, list);
    }
    return map;
  }, [installed]);

  // Installed versions that are retired in the manifest (e.g. AIStor builds
  // that need a paid license and fail Console login without one).
  const retiredVersions = useMemo(
    () => new Set(catalog.filter((c) => c.retired).map((c) => c.version)),
    [catalog],
  );
  const retiredInstalled = useMemo(
    () => installed.filter((s) => retiredVersions.has(s.version)),
    [installed, retiredVersions],
  );

  const runAudit = useCallback(async (announce = true) => {
    setAuditing(true);
    try {
      const problems = await api.auditServers();
      setAudit(problems);
      const count = Object.keys(problems).length;
      if (announce) {
        onToast(
          count === 0 ? 'success' : 'error',
          count === 0 ? '所有已安装二进制检查通过' : `发现 ${count} 个已安装二进制存在问题`,
        );
      }
      await onChanged();
    } catch (e) {
      onToast('error', toAppError(e).message);
    } finally {
      setAuditing(false);
    }
  }, [onChanged, onToast]);

  useEffect(() => {
    void runAudit(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const startInstall = useCallback(
    async (version: string) => {
      setBusyVersion(version);
      try {
        await api.installServer(version);
        onToast('info', `已开始下载并安装 ${version}，请留意进度`);
      } catch (e) {
        const err = toAppError(e);
        onToast('error', `${err.message}${err.suggestion ? `（${err.suggestion}）` : ''}`);
      } finally {
        setBusyVersion(null);
      }
    },
    [onToast],
  );

  const confirmRemove = useCallback(async () => {
    if (!removeTarget) return;
    const target = removeTarget;
    setRemoveTarget(null);
    try {
      await api.removeServer(target.version, false);
      onToast('success', `已移除 Server ${target.version}`);
      await onChanged();
      await runAudit(false);
    } catch (e) {
      const err = toAppError(e);
      onToast('error', `${err.message}${err.suggestion ? `（${err.suggestion}）` : ''}`);
    }
  }, [onChanged, onToast, removeTarget, runAudit]);

  return (
    <div data-testid="versions-page">
      <div className="page-header">
        <div>
          <h1 className="page-title">Server 版本</h1>
          <p className="page-subtitle">
            应用在受控目录中统一管理 MinIO Server 二进制，不依赖 Homebrew 或系统 PATH。
          </p>
        </div>
        <div className="toolbar" style={{ marginTop: 0 }}>
          <button className="btn" onClick={() => runAudit(true)} disabled={auditing} data-testid="audit-servers">
            {auditing ? <span className="spinner" /> : null}
            重新校验已安装
          </button>
        </div>
      </div>

      <div className="alert info" style={{ marginBottom: 14 }}>
        <div>
          下载前会校验 SHA-256 与 Mach-O CPU 架构；校验失败不会留下半安装状态。
          MinIO 社区版采用 GNU AGPLv3 许可，无需许可证即可使用。
        </div>
      </div>

      {retiredInstalled.length > 0 && (
        <div className="alert warning" style={{ marginBottom: 14 }} data-testid="retired-installed-warning">
          <div>
            <strong>已安装的旧版 AIStor 无法登录 Console：</strong>
            {retiredInstalled.map((s) => s.version).join('、')}
            。该版本需要商业许可证，未安装许可证时 Console 登录会报 invalid Login，S3 操作也会被拒绝。
            请下载并安装社区版，然后编辑配置切换到社区版；旧数据目录会被社区版拒绝读取，需要改用新的数据目录。
          </div>
        </div>
      )}

      <div className="card">
        <div className="card-title">可用版本（内置受支持清单）</div>
        {catalog.length === 0 && <div className="empty-state">暂无可用版本</div>}
        {catalog.map((entry) => {
          const installedList = installedByVersion.get(entry.version) ?? [];
          const isInstalled = installedList.some((s) => s.architecture === entry.architecture);
          const progress = downloads[entry.version];
          const downloading =
            progress && progress.phase !== 'done' && progress.phase !== 'error';
          const errorProgress = progress?.phase === 'error' ? progress : null;
          const problem = audit[entry.version];
          const isRetired = entry.retired;
          return (
            <div key={entry.version} className="list-row" data-testid={`catalog-${entry.version}`}>
              <div className="list-row-main">
                <div className="list-row-title">
                  <span className="mono">{entry.version}</span>
                  {isRetired ? (
                    <span className="badge bad">已停用（需许可证）</span>
                  ) : (
                    <span className="badge ok">受支持</span>
                  )}
                  {isInstalled && <span className="badge ok">已安装</span>}
                  {!isRetired && !entry.supported && (
                    <span className="badge idle">当前架构不支持</span>
                  )}
                  {entry.verified && <span className="badge ok">SHA-256 已固定</span>}
                </div>
                <div className="list-row-sub">
                  架构：{entry.architecture} · 来源：{entry.source} · 许可：{entry.license}
                </div>
                <div className="list-row-sub">{entry.notes}</div>
                {isRetired && (
                  <div className="alert warning" style={{ marginTop: 8 }}>
                    <div>
                      该版本为商业 AIStor 免费版，未安装许可证时 Console 登录会报 invalid Login；
                      请改用列表中的社区版（无需许可证）。
                    </div>
                  </div>
                )}
                {entry.sha256 && (
                  <div className="list-row-sub mono" style={{ userSelect: 'text' }}>
                    SHA-256: {entry.sha256}
                  </div>
                )}
                {problem && (
                  <div className="alert error" style={{ marginTop: 8 }}>
                    <div>{problem}</div>
                  </div>
                )}
                {downloading && progress && (
                  <div style={{ marginTop: 8 }}>
                    <div className="form-hint">{progress.message}</div>
                    <div className="progress">
                      <div
                        className="progress-bar"
                        style={{ width: `${progress.percent ?? 8}%` }}
                      />
                    </div>
                  </div>
                )}
                {errorProgress && (
                  <div className="alert error" style={{ marginTop: 8 }}>
                    <div>
                      安装失败：{errorProgress.message}
                      <div style={{ marginTop: 6 }}>
                        <button
                          className="btn small"
                          onClick={() => startInstall(entry.version)}
                          data-testid={`retry-install-${entry.version}`}
                        >
                          重试
                        </button>
                      </div>
                    </div>
                  </div>
                )}
              </div>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                {!isInstalled && !downloading && !isRetired && (
                  <button
                    className="btn primary"
                    onClick={() => startInstall(entry.version)}
                    disabled={!entry.supported || busyVersion === entry.version}
                    data-testid={`install-${entry.version}`}
                  >
                    {busyVersion === entry.version ? <span className="spinner" /> : null}
                    下载并安装
                  </button>
                )}
                {downloading && (
                  <button
                    className="btn"
                    onClick={() => api.cancelInstall(entry.version).catch(() => undefined)}
                    data-testid={`cancel-install-${entry.version}`}
                  >
                    取消
                  </button>
                )}
                {isInstalled && (
                  <button
                    className="btn danger"
                    onClick={() => {
                      const target = installedList.find((s) => s.architecture === entry.architecture);
                      if (target) setRemoveTarget(target);
                    }}
                    data-testid={`remove-${entry.version}`}
                  >
                    移除
                  </button>
                )}
              </div>
            </div>
          );
        })}
      </div>

      <div className="card">
        <div className="card-title">已安装版本</div>
        {installed.length === 0 && (
          <div className="empty-state">
            <h3>尚未安装任何 Server</h3>
            <div>请在上方选择一个受支持版本并点击「下载并安装」。</div>
          </div>
        )}
        {installed.map((s) => (
          <div key={`${s.version}-${s.architecture}`} className="list-row" data-testid={`installed-${s.version}`}>
            <div className="list-row-main">
              <div className="list-row-title">
                <span className="mono">{s.version}</span>
                <span className="badge idle">{s.architecture}</span>
                {s.verified && <span className="badge ok">校验通过</span>}
                {retiredVersions.has(s.version) && (
                  <span className="badge bad">需许可证，无法登录</span>
                )}
              </div>
              <div className="list-row-sub mono">{s.binaryPath}</div>
              <div className="list-row-sub">
                来源：{s.source} · 安装时间：{formatDateTime(s.installedAt)}
              </div>
              <div className="list-row-sub mono">SHA-256: {s.checksum}</div>
              {retiredVersions.has(s.version) && (
                <div className="list-row-sub">
                  该版本为商业 AIStor 版，请下载社区版后编辑配置切换版本，并使用新的数据目录。
                </div>
              )}
            </div>
          </div>
        ))}
      </div>

      {removeTarget && (
        <ConfirmDialog
          title="移除已安装的 Server 版本"
          danger
          confirmLabel="确认移除"
          onConfirm={confirmRemove}
          onCancel={() => setRemoveTarget(null)}
        >
          <p>
            确定移除 <span className="mono">{removeTarget.version}</span>（{removeTarget.architecture}）吗？
          </p>
          <p>只会删除应用管理目录中的 Server 二进制与记录，不会删除任何配置或对象数据目录。</p>
          <div className="mono" style={{ background: 'var(--bg)', padding: 8, borderRadius: 6 }}>
            {removeTarget.binaryPath}
          </div>
        </ConfirmDialog>
      )}
    </div>
  );
}
