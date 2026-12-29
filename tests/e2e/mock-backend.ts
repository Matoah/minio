/**
 * In-browser mock of the Tauri command/event backend.
 *
 * It mirrors the Rust backend contract (camelCase payloads, structured
 * AppError, events) so the Playwright suite exercises the real UI flows in a
 * plain Chromium browser. Self-contained: installed via `addInitScript`.
 */

export interface MockBackendConfig {
  /** Start directly in the main shell (onboarding already completed). */
  onboardingCompleted?: boolean;
  /** Pre-seed profiles. */
  profiles?: Array<{
    id: string;
    name: string;
    description?: string;
    serverVersion?: string;
    dataPath: string;
    apiPort: number;
    consolePort: number;
    rootUser?: string;
    apiAddress?: string;
    consoleAddress?: string;
  }>;
  /** Mark server version installed. */
  serverInstalled?: boolean;
  /** Simulate an occupied API port during start checks. */
  apiPortOccupied?: boolean;
  /** Simulate that the last stop takes forever (for force-kill flow). */
  stopTimesOut?: boolean;
  /** Simulate server failing to start. */
  startFails?: string;
  /** Initial installed servers / audit problems. */
  auditProblems?: Record<string, string>;
  /** Data path returned by get_environment_info. */
  appDataDir?: string;
  /** Log lines emitted right after start. */
  startLogs?: Array<{ stream: string; line: string }>;
  /** Initial close-window behavior. */
  closeWindowBehavior?: 'hide' | 'hideWithTray' | 'quit';
}

export function mockBackendInit(config: MockBackendConfig): void {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  type AnyRecord = Record<string, any>;
  const listeners: Record<string, Array<(payload: unknown) => void>> = {};
  const emit = (event: string, payload: unknown) => {
    for (const fn of listeners[event] ?? []) fn(payload);
  };
  const now = () => new Date().toISOString();
  const VERSION = 'RELEASE.2025-09-07T16-13-09Z';
  const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
  const clone = <T,>(v: T): T => JSON.parse(JSON.stringify(v));

  const state: AnyRecord = {
    profiles: [] as AnyRecord[],
    installed: [] as AnyRecord[],
    catalogInstalled: config.serverInstalled ?? false,
    settings: {
      selectedProfileId: null as string | null,
      defaultProfileId: null as string | null,
      exitBehavior: 'ask',
      closeWindowBehavior: config.closeWindowBehavior ?? 'hide',
      loginStart: false,
      logRetentionDays: 14,
      statusCheckIntervalSecs: 8,
      onboardingCompleted: config.onboardingCompleted ?? false,
      notificationsEnabled: true,
    },
    service: {} as Record<string, AnyRecord>,
    liveLogs: {} as Record<string, AnyRecord[]>,
    historyLogs: {} as Record<string, AnyRecord[]>,
    downloads: {} as Record<string, { cancel: boolean }>,
    exported: [] as Array<{ profileId: string; destination: string }>,
    exitResult: null as null | { stopServer: boolean },
    profileSeq: 1,
  };

  const makeProfile = (p: AnyRecord): AnyRecord => ({
    id: p.id,
    name: p.name,
    description: p.description ?? '',
    serverVersion: p.serverVersion ?? VERSION,
    dataPath: p.dataPath,
    apiAddress: p.apiAddress ?? '127.0.0.1',
    apiPort: p.apiPort,
    consoleAddress: p.consoleAddress ?? '127.0.0.1',
    consolePort: p.consolePort,
    rootUser: p.rootUser ?? 'minioadmin',
    rootPasswordRef: `keychain:com.matoah.minio-desktop:profile:${p.id}`,
    extraArgs: p.extraArgs ?? [],
    envVars: p.envVars ?? {},
    autoStart: p.autoStart ?? false,
    createdAt: p.createdAt ?? now(),
    updatedAt: p.updatedAt ?? now(),
  });

  for (const p of config.profiles ?? []) {
    state.profiles.push(makeProfile(p));
    state.service[p.id] = {
      state: 'stopped',
      pid: null,
      startedAt: null,
      message: null,
      suggestion: null,
      serverVersion: p.serverVersion ?? VERSION,
      healthy: false,
      lastExitAt: null,
    };
    state.liveLogs[p.id] = [];
    state.historyLogs[p.id] = [];
  }
  if (config.profiles && config.profiles.length > 0 && !state.settings.selectedProfileId) {
    state.settings.selectedProfileId = config.profiles[0].id;
  }
  if (state.catalogInstalled || (config.profiles && config.profiles.length > 0)) {
    // A seeded profile implies the server version is installed for the mock.
    state.catalogInstalled = true;
  }
  if (state.catalogInstalled) {
    state.installed.push({
      id: `installed-${VERSION}`,
      version: VERSION,
      architecture: 'arm64',
      binaryPath: `/Users/test/Library/Application Support/MinIO/servers/${VERSION}-arm64/minio`,
      source: 'MinIO 官方 GitHub Releases (minio/minio)',
      checksum: '7c3b3039b76e55a1b80935848ed83998d5e8d317374f87851f46a019ff5c0aa4',
      verified: true,
      installedAt: now(),
    });
  }

  const err = (code: string, message: string, suggestion?: string) => ({
    code,
    message,
    suggestion: suggestion ?? null,
  });
  const fail = (code: string, message: string, suggestion?: string) => {
    throw err(code, message, suggestion);
  };

  const catalogEntry = () => ({
    version: VERSION,
    label: 'MinIO Server (最新)',
    source: 'MinIO 官方 GitHub Releases (minio/minio)',
    license: 'GNU AGPLv3',
    notes: '经 SHA-256 校验后安装。',
    verified: true,
    installed: state.catalogInstalled,
    architecture: 'arm64',
    downloadSizeApproxBytes: null,
    supported: true,
    binaryUrl: `https://github.com/minio/minio/releases/download/${VERSION}/minio.darwin-arm64.${VERSION}`,
    sha256: '7c3b3039b76e55a1b80935848ed83998d5e8d317374f87851f46a019ff5c0aa4',
    retired: false,
  });

  const statusFor = (profileId: string) => {
    const p = state.profiles.find((x: AnyRecord) => x.id === profileId);
    const s = state.service[profileId] ?? { state: 'stopped' };
    const runningOther = Object.entries(state.service).find(
      ([id, st]: [string, AnyRecord]) =>
        id !== profileId && (st.state === 'running' || st.state === 'starting'),
    );
    let currentState = s.state;
    if (!state.catalogInstalled && currentState === 'stopped') currentState = 'notInstalled';
    return {
      profileId,
      state: currentState,
      pid: s.pid ?? null,
      startedAt: s.startedAt ?? null,
      message: s.message ?? null,
      suggestion: s.suggestion ?? null,
      serverVersion: s.serverVersion ?? p?.serverVersion ?? VERSION,
      apiEndpoint: `http://${p?.apiAddress ?? '127.0.0.1'}:${p?.apiPort ?? 9000}`,
      consoleUrl: `http://${p?.consoleAddress ?? '127.0.0.1'}:${p?.consolePort ?? 9001}`,
      healthy: s.healthy ?? false,
      otherRunningProfileId: runningOther ? runningOther[0] : null,
      lastExitAt: s.lastExitAt ?? null,
    };
  };

  const profileWithStatus = (p: AnyRecord) => ({
    profile: clone(p),
    status: statusFor(p.id),
    hasCredential: true,
  });

  const setStatus = (
    profileId: string,
    patch: AnyRecord,
  ) => {
    state.service[profileId] = { ...(state.service[profileId] ?? {}), ...patch };
    emit('service-status', statusFor(profileId));
  };

  const pushLog = (profileId: string, stream: string, line: string, level = 'info') => {
    const entry = {
      seq: (state.liveLogs[profileId]?.length ?? 0) + 1,
      timestamp: new Date().toISOString().slice(0, 23).replace('T', ' '),
      stream,
      level,
      line,
    };
    state.liveLogs[profileId] = [...(state.liveLogs[profileId] ?? []), entry];
    state.historyLogs[profileId] = [...(state.historyLogs[profileId] ?? []), entry];
    emit('service-log', { profileId, entry });
  };

  const validate = (input: AnyRecord, profileId: string | null) => {
    const checks: AnyRecord[] = [];
    const name = String(input.name ?? '').trim();
    const dup = state.profiles.find(
      (p: AnyRecord) =>
        p.id !== profileId && p.name.toLowerCase() === name.toLowerCase(),
    );
    checks.push({
      id: 'name',
      label: '配置名称',
      ok: name.length > 0,
      severity: name.length > 0 ? 'ok' : 'error',
      message: name.length > 0 ? '配置名称有效' : '配置名称不能为空',
      suggestion: name.length > 0 ? null : '请填写配置名称',
    });
    if (name.length > 0 && dup) {
      checks.push({
        id: 'name_duplicate',
        label: '配置名称唯一性',
        ok: false,
        severity: 'error',
        message: `已存在同名配置「${dup.name}」，请更换名称`,
        suggestion: '配置名称必须唯一（不区分大小写）',
      });
    }
    const userOk = String(input.rootUser ?? '').trim().length > 0;
    checks.push({
      id: 'root_user',
      label: 'Root 用户名',
      ok: userOk,
      severity: userOk ? 'ok' : 'error',
      message: userOk ? 'Root 用户名已填写' : 'Root 用户名不能为空',
      suggestion: userOk ? null : '填写 MinIO 管理员用户名，例如 minioadmin',
    });

    const addrOk = (a: string) => /^(\d{1,3}\.){3}\d{1,3}$/.test(a) || a === '::1' || a === '::';
    const apiAddrOk = addrOk(String(input.apiAddress ?? ''));
    const consoleAddrOk = addrOk(String(input.consoleAddress ?? ''));
    const apiPortOk = input.apiPort >= 1 && input.apiPort <= 65535;
    const consolePortOk = input.consolePort >= 1 && input.consolePort <= 65535;
    const portsDistinct = input.apiPort !== input.consolePort;
    const apiBad = !apiAddrOk || !apiPortOk || !portsDistinct;
    const consoleBad = !consoleAddrOk || !consolePortOk || !portsDistinct;
    checks.push({
      id: 'api_address',
      label: 'API 监听地址',
      ok: !apiBad,
      severity: !apiBad
        ? input.apiAddress === '127.0.0.1'
          ? 'ok'
          : 'warning'
        : 'error',
      message: !apiBad
        ? input.apiAddress === '127.0.0.1'
          ? 'API 监听地址有效（仅本机可访问）'
          : `API 监听地址为 ${input.apiAddress}，将对本机以外的设备开放访问`
        : 'API 监听地址或端口无效',
      suggestion: apiBad ? '请修改为合法地址与端口，例如 127.0.0.1:9000' : null,
    });
    checks.push({
      id: 'console_address',
      label: 'Console 监听地址',
      ok: !consoleBad,
      severity: !consoleBad
        ? input.consoleAddress === '127.0.0.1'
          ? 'ok'
          : 'warning'
        : 'error',
      message: !consoleBad
        ? input.consoleAddress === '127.0.0.1'
          ? 'Console 监听地址有效（仅本机可访问）'
          : `Console 监听地址为 ${input.consoleAddress}，将对本机以外的设备开放访问`
        : 'Console 监听地址或端口无效',
      suggestion: consoleBad ? '请修改为合法地址与端口，例如 127.0.0.1:9001' : null,
    });

    let argsOk = true;
    for (const a of (input.extraArgs ?? []) as string[]) {
      if (!a || a.includes('\0')) argsOk = false;
    }
    checks.push({
      id: 'extra_args',
      label: '额外启动参数',
      ok: argsOk,
      severity: argsOk ? 'ok' : 'error',
      message: argsOk ? '额外启动参数格式有效' : '额外启动参数不能包含空字符串或非法字符',
      suggestion: argsOk ? null : '移除空参数后重试',
    });

    let envOk = true;
    let badKey = '';
    for (const k of Object.keys((input.envVars ?? {}) as Record<string, string>)) {
      if (!k.toUpperCase().startsWith('MINIO_')) {
        envOk = false;
        badKey = k;
        break;
      }
    }
    checks.push({
      id: 'env_vars',
      label: '环境变量',
      ok: envOk,
      severity: envOk ? 'ok' : 'error',
      message: envOk ? '环境变量格式有效' : `环境变量 ${badKey} 不被允许`,
      suggestion: envOk ? null : '仅支持 MINIO_ 开头的环境变量',
    });

    if (!state.catalogInstalled) {
      checks.push({
        id: 'server_version',
        label: 'Server 版本',
        ok: true,
        severity: 'warning',
        message: `Server ${input.serverVersion} 尚未安装，保存后需先在「Server 版本」页面下载`,
        suggestion: '可在「Server 版本」页面下载并安装该版本',
      });
    } else {
      checks.push({
        id: 'server_version',
        label: 'Server 版本',
        ok: true,
        severity: 'ok',
        message: `已安装 Server ${input.serverVersion}`,
        suggestion: null,
      });
    }

    const existing = profileId
      ? state.profiles.find((p: AnyRecord) => p.id === profileId)
      : null;
    const pwProvided =
      typeof input.rootPassword === 'string' && input.rootPassword.length > 0;
    const pwOk = pwProvided || Boolean(existing);
    checks.push({
      id: 'root_password',
      label: 'Root 密码',
      ok: pwOk,
      severity: pwOk ? 'ok' : 'error',
      message: pwOk ? '已设置 Root 密码' : '尚未设置 Root 密码',
      suggestion: pwOk ? null : '请设置 Root 密码（至少 8 位）',
    });
    if (pwProvided && input.rootPassword.length < 8) {
      checks.push({
        id: 'root_password_strength',
        label: '密码强度',
        ok: true,
        severity: 'warning',
        message: 'Root 密码少于 8 位，安全性较弱',
        suggestion: '建议使用至少 8 位、包含字母和数字的强密码',
      });
    }

    const dataPath = String(input.dataPath ?? '').trim();
    if (!dataPath) {
      checks.push({
        id: 'data_path',
        label: '数据目录',
        ok: false,
        severity: 'error',
        message: '数据目录不能为空',
        suggestion: '选择一个用于存储对象数据的本地目录',
      });
    } else {
      const conflict = state.profiles.find(
        (p: AnyRecord) => p.id !== profileId && p.dataPath === dataPath,
      );
      if (conflict) {
        checks.push({
          id: 'data_path_conflict',
          label: '数据目录冲突',
          ok: false,
          severity: 'error',
          message: `该数据目录已被配置「${conflict.name}」使用：${dataPath}`,
          suggestion: '不同配置应使用不同的数据目录，请选择其他目录',
        });
      }
      if (dataPath.includes('missing')) {
        checks.push({
          id: 'data_path',
          label: '数据目录',
          ok: false,
          severity: 'warning',
          message: `数据目录尚不存在：${dataPath}，可在确认后创建`,
          suggestion: '保存或启动时确认后将自动创建该目录',
        });
      } else if (dataPath.includes('denied')) {
        checks.push({
          id: 'data_path',
          label: '数据目录',
          ok: false,
          severity: 'error',
          message: `数据目录不可读写：${dataPath}（没有写入权限）`,
          suggestion: '请检查目录权限，或选择其他可写目录',
        });
      } else {
        checks.push({
          id: 'data_path',
          label: '数据目录',
          ok: true,
          severity: 'ok',
          message: `数据目录存在且可读写：${dataPath}`,
          suggestion: null,
        });
      }
    }

    return {
      ok: !checks.some((c) => c.severity === 'error'),
      checks,
      canCreateDataDir: dataPath.includes('missing'),
    };
  };

  const startCheck = (profileId: string, allowCreate: boolean) => {
    const p = state.profiles.find((x: AnyRecord) => x.id === profileId);
    if (!p) fail('profile_not_found', '配置不存在');
    const checks: AnyRecord[] = [];
    checks.push({
      id: 'server_binary',
      label: 'Server 二进制',
      ok: state.catalogInstalled,
      severity: state.catalogInstalled ? 'ok' : 'error',
      message: state.catalogInstalled
        ? `Server 二进制可用：/servers/${p.serverVersion}-arm64/minio`
        : '未找到已安装的 Server 版本',
      suggestion: state.catalogInstalled ? null : '请在「Server 版本」页面下载并安装该版本',
    });
    checks.push({
      id: 'credentials',
      label: '访问凭证',
      ok: true,
      severity: 'ok',
      message: 'Root 凭证已保存在安全存储中',
      suggestion: null,
    });
    if (p.dataPath.includes('missing') && !allowCreate) {
      checks.push({
        id: 'data_path',
        label: '数据目录',
        ok: false,
        severity: 'warning',
        message: `数据目录尚不存在：${p.dataPath}，可在确认后创建`,
        suggestion: '确认后将自动创建该目录',
      });
    } else {
      checks.push({
        id: 'data_path',
        label: '数据目录',
        ok: true,
        severity: 'ok',
        message: `数据目录可读写：${p.dataPath}`,
        suggestion: null,
      });
    }
    const otherRunning = Object.entries(state.service).find(
      ([id, st]: [string, AnyRecord]) =>
        id !== profileId && (st.state === 'running' || st.state === 'starting'),
    );
    if (config.apiPortOccupied || (config as AnyRecord).portOccupied) {
      checks.push({
        id: 'api_port',
        label: 'API 端口',
        ok: false,
        severity: 'error',
        message: `API 端口 ${p.apiAddress}:${p.apiPort} 已被占用`,
        suggestion: '请修改监听端口，建议改用端口 9002（不会自动结束占用进程）',
      });
    } else {
      checks.push({
        id: 'api_port',
        label: 'API 端口',
        ok: true,
        severity: 'ok',
        message: `API 端口 ${p.apiAddress}:${p.apiPort} 可用`,
        suggestion: null,
      });
      checks.push({
        id: 'console_port',
        label: 'Console 端口',
        ok: true,
        severity: 'ok',
        message: `Console 端口 ${p.consoleAddress}:${p.consolePort} 可用`,
        suggestion: null,
      });
    }
    if (otherRunning) {
      const other = state.profiles.find((x: AnyRecord) => x.id === otherRunning[0]);
      checks.push({
        id: 'single_instance',
        label: '单实例模式',
        ok: false,
        severity: 'error',
        message: `配置「${other?.name ?? otherRunning[0]}」当前正在运行，MVP 仅支持单实例运行`,
        suggestion: '请先停止正在运行的实例，再启动本配置',
      });
    }
    const ok = !checks.some((c) => c.severity === 'error');
    const canCreate =
      checks.some((c) => c.id === 'data_path' && c.severity === 'warning') && !allowCreate;
    return { ok: ok && !canCreate, checks, canCreateDataDir: canCreate };
  };

  const start = async (profileId: string, allowCreate: boolean) => {
    const p = state.profiles.find((x: AnyRecord) => x.id === profileId);
    if (!p) fail('profile_not_found', '配置不存在');
    const report = startCheck(profileId, allowCreate);
    if (!report.ok) {
      const firstErr = report.checks.find(
        (c: AnyRecord) => c.severity === 'error',
      );
      fail(
        'preflight_failed',
        firstErr ? `${firstErr.label}：${firstErr.message}` : '启动前检查未通过',
        firstErr?.suggestion,
      );
    }
    setStatus(profileId, {
      state: 'starting',
      pid: null,
      startedAt: now(),
      message: '正在启动 MinIO Server…',
      suggestion: null,
      healthy: false,
      lastExitAt: null,
    });
    await wait(250);
    if (config.startFails) {
      setStatus(profileId, {
        state: 'abnormal',
        pid: null,
        message: `MinIO Server 启动后立即退出：${config.startFails}`,
        suggestion: '端口已被其他进程占用：请修改 API/Console 端口后重试',
        healthy: false,
        lastExitAt: now(),
      });
      pushLog(profileId, 'stderr', `ERROR ${config.startFails}`, 'error');
      fail('startup_exited', `MinIO Server 启动后立即退出：${config.startFails}`, '端口已被其他进程占用');
    }
    const pid = 40000 + Math.floor(Math.random() * 10000);
    setStatus(profileId, {
      state: 'running',
      pid,
      startedAt: now(),
      message: null,
      suggestion: null,
      healthy: true,
      lastExitAt: null,
    });
    const logs = config.startLogs ?? [
      { stream: 'stdout', line: 'INFO: First-time cluster setup completed successfully' },
      { stream: 'stdout', line: `API: http://${p.apiAddress}:${p.apiPort}` },
      { stream: 'stdout', line: `WebUI: http://${p.consoleAddress}:${p.consolePort}` },
    ];
    for (const l of logs) {
      pushLog(
        profileId,
        l.stream,
        l.line,
        l.line.toLowerCase().includes('error') ? 'error' : 'info',
      );
    }
    emit('app-notify', {
      title: 'MinIO 已启动',
      body: `http://${p.apiAddress}:${p.apiPort} 正在运行`,
    });
    return statusFor(profileId);
  };

  const stop = async (profileId: string) => {
    const current = state.service[profileId];
    if (!current || (current.state !== 'running' && current.state !== 'starting' && current.state !== 'stopping')) {
      fail('not_running', '当前配置没有正在运行的受管实例');
    }
    setStatus(profileId, {
      state: 'stopping',
      message: '正在停止 MinIO Server…',
      suggestion: null,
      healthy: false,
    });
    await wait(200);
    if (config.stopTimesOut) {
      setStatus(profileId, {
        state: 'stopping',
        message: '停止超时：进程未在限定时间内退出',
        suggestion: '可在确认后使用「强制结束」终止该进程',
        healthy: false,
      });
      fail('stop_timeout', '停止超时：MinIO Server 进程未在限定时间内退出', '可在确认后使用「强制结束」');
    }
    setStatus(profileId, {
      state: 'stopped',
      pid: null,
      startedAt: null,
      message: null,
      suggestion: null,
      healthy: false,
      lastExitAt: now(),
    });
    return statusFor(profileId);
  };

  const installServer = async (version: string) => {
    if (state.catalogInstalled) fail('already_installed', '该版本已安装');
    state.downloads[version] = { cancel: false };
    const total = 1000;
    const emitProgress = (phase: string, downloaded: number, message: string) =>
      emit('download-progress', {
        version,
        architecture: 'arm64',
        phase,
        downloadedBytes: downloaded,
        totalBytes: total,
        percent: Math.round((downloaded / total) * 100),
        message,
      });
    emitProgress('downloading', 0, '正在下载 MinIO Server…');
    await wait(120);
    emitProgress('downloading', 500, '正在下载 MinIO Server… 50%');
    await wait(120);
    if (state.downloads[version]?.cancel) {
      delete state.downloads[version];
      emitProgress('error', 0, '下载已取消');
      fail('download_cancelled', '下载已取消');
    }
    emitProgress('verifying', total, '正在校验文件完整性与架构…');
    await wait(120);
    state.catalogInstalled = true;
    state.installed = [
      {
        id: `installed-${version}`,
        version,
        architecture: 'arm64',
        binaryPath: `/Users/test/Library/Application Support/MinIO/servers/${version}-arm64/minio`,
        source: 'MinIO 官方 GitHub Releases (minio/minio)',
        checksum: '7c3b3039b76e55a1b80935848ed83998d5e8d317374f87851f46a019ff5c0aa4',
        verified: true,
        installedAt: now(),
      },
    ];
    delete state.downloads[version];
    emitProgress('done', total, `MinIO Server ${version} 安装完成，SHA-256 校验通过`);
    emit('app-notify', { title: 'MinIO Server 已安装', body: `版本 ${version} 校验通过` });
  };

  const invoke = async (cmd: string, args: AnyRecord = {}): Promise<unknown> => {
    switch (cmd) {
      case 'get_environment_info':
        return {
          osVersion: '15.8.5',
          osSupported: true,
          architecture: 'arm64',
          appDataDir: config.appDataDir ?? '/Users/test/Library/Application Support/MinIO',
          appDataDirWritable: true,
          credentialBackend: 'macos-keychain',
          loginStartRegistered: false,
          minimumMacos: '12.0',
          firstRun: state.profiles.length === 0,
        };
      case 'get_settings':
        return clone(state.settings);
      case 'update_settings': {
        const incoming = args.settings as AnyRecord;
        if (incoming.logRetentionDays < 1 || incoming.logRetentionDays > 365) {
          fail('settings_invalid', '日志保留天数必须在 1 - 365 之间');
        }
        if (incoming.statusCheckIntervalSecs < 5 || incoming.statusCheckIntervalSecs > 60) {
          fail('settings_invalid', '状态检测间隔必须在 5 - 60 秒之间');
        }
        state.settings = { ...state.settings, ...incoming };
        return clone(state.settings);
      }
      case 'list_profiles':
        return state.profiles.map(profileWithStatus);
      case 'get_profile': {
        const p = state.profiles.find((x: AnyRecord) => x.id === args.id);
        if (!p) fail('profile_not_found', '配置不存在');
        return clone(p);
      }
      case 'list_templates':
        return [
          {
            id: 'local-dev',
            name: '本地开发',
            description: '个人开发，默认端口，仅本机访问',
            apiAddress: '127.0.0.1',
            apiPort: 9000,
            consoleAddress: '127.0.0.1',
            consolePort: 9001,
            warning: null,
          },
          {
            id: 'local-test',
            name: '本地测试',
            description: '测试环境，独立端口，仅本机访问',
            apiAddress: '127.0.0.1',
            apiPort: 9100,
            consoleAddress: '127.0.0.1',
            consolePort: 9101,
            warning: null,
          },
          {
            id: 'lan-share',
            name: '局域网共享',
            description: '监听所有网卡',
            apiAddress: '0.0.0.0',
            apiPort: 9000,
            consoleAddress: '0.0.0.0',
            consolePort: 9001,
            warning: '将监听 0.0.0.0，局域网内其他设备可访问该服务，请确保使用强密码。',
          },
        ];
      case 'list_catalog':
        return [catalogEntry()];
      case 'list_installed_servers':
        return clone(state.installed);
      case 'install_server': {
        void installServer(args.version).catch(() => undefined);
        return null;
      }
      case 'cancel_install': {
        if (state.downloads[args.version]) state.downloads[args.version].cancel = true;
        return null;
      }
      case 'remove_server': {
        const using = state.profiles.filter(
          (p: AnyRecord) => p.serverVersion === args.version,
        );
        if (!args.force && using.length > 0) {
          fail(
            'version_in_use',
            `以下配置正在使用该版本：${using.map((p: AnyRecord) => p.name).join('、')}`,
            '请先修改这些配置绑定的 Server 版本，或保留该版本',
          );
        }
        state.catalogInstalled = false;
        state.installed = [];
        return null;
      }
      case 'audit_servers':
        return clone(config.auditProblems ?? {});
      case 'validate_profile_input':
        return validate(args.input ?? {}, args.profileId ?? null);
      case 'create_profile': {
        const input = args.input as AnyRecord;
        const report = validate(input, null);
        if (!report.ok) {
          const first = report.checks.find((c: AnyRecord) => c.severity === 'error');
          fail('validation_failed', first ? `${first.label}：${first.message}` : '配置校验未通过', first?.suggestion);
        }
        if (!input.rootPassword) fail('password_required', '新建配置必须设置 Root 密码');
        const id = `profile-${state.profileSeq++}`;
        const p = makeProfile({ ...input, id });
        state.profiles.push(p);
        state.service[id] = {
          state: 'stopped',
          pid: null,
          startedAt: null,
          message: null,
          suggestion: null,
          serverVersion: p.serverVersion,
          healthy: false,
          lastExitAt: null,
        };
        state.liveLogs[id] = [];
        state.historyLogs[id] = [];
        if (!state.settings.selectedProfileId) state.settings.selectedProfileId = id;
        return clone(p);
      }
      case 'update_profile': {
        const existing = state.profiles.find((x: AnyRecord) => x.id === args.id);
        if (!existing) fail('profile_not_found', '配置不存在');
        const input = args.input as AnyRecord;
        if (
          (state.service[args.id]?.state === 'running' ||
            state.service[args.id]?.state === 'starting') &&
          existing.dataPath !== input.dataPath
        ) {
          fail('running_data_path_change', '服务运行中不能修改数据目录', '请先停止服务，修改数据目录后重新启动');
        }
        const report = validate(input, args.id);
        if (!report.ok) {
          const first = report.checks.find((c: AnyRecord) => c.severity === 'error');
          fail('validation_failed', first ? `${first.label}：${first.message}` : '配置校验未通过', first?.suggestion);
        }
        Object.assign(existing, makeProfile({ ...existing, ...input, id: existing.id, createdAt: existing.createdAt, updatedAt: now() }));
        return clone(existing);
      }
      case 'duplicate_profile': {
        const src = state.profiles.find((x: AnyRecord) => x.id === args.id);
        if (!src) fail('profile_not_found', '配置不存在');
        const base = args.newName ?? `${src.name} 副本`;
        let name = base;
        let n = 1;
        while (state.profiles.some((p: AnyRecord) => p.name.toLowerCase() === name.toLowerCase())) {
          name = `${base} ${n++}`;
        }
        const id = `profile-${state.profileSeq++}`;
        const copy = makeProfile({
          ...clone(src),
          id,
          name,
          dataPath: `${src.dataPath}-副本`,
          createdAt: now(),
          updatedAt: now(),
        });
        state.profiles.push(copy);
        state.service[id] = { ...state.service[src.id], state: 'stopped', pid: null, startedAt: null };
        state.liveLogs[id] = [];
        state.historyLogs[id] = [];
        return clone(copy);
      }
      case 'delete_profile': {
        const id = args.id as string;
        const st = state.service[id]?.state;
        if (st === 'running' || st === 'starting') {
          fail('profile_running', '服务正在运行，不能删除该配置', '请先停止服务，再删除配置');
        }
        state.profiles = state.profiles.filter((x: AnyRecord) => x.id !== id);
        delete state.service[id];
        if (state.settings.selectedProfileId === id) {
          state.settings.selectedProfileId = state.profiles[0]?.id ?? null;
        }
        return null;
      }
      case 'set_selected_profile':
        state.settings.selectedProfileId = args.id;
        return null;
      case 'set_default_profile':
        state.settings.defaultProfileId = args.id ?? null;
        return null;
      case 'check_profile_start':
        return startCheck(args.profileId, Boolean(args.allowCreateDataDir));
      case 'start_profile':
        return start(args.profileId, Boolean(args.allowCreateDataDir));
      case 'stop_profile':
        return stop(args.profileId);
      case 'restart_profile': {
        const st = state.service[args.profileId]?.state;
        if (st === 'running' || st === 'starting') await stop(args.profileId);
        return start(args.profileId, Boolean(args.allowCreateDataDir));
      }
      case 'force_kill_profile': {
        setStatus(args.profileId, {
          state: 'stopped',
          pid: null,
          startedAt: null,
          message: '已强制结束 MinIO Server 进程',
          suggestion: null,
          healthy: false,
          lastExitAt: now(),
        });
        return statusFor(args.profileId);
      }
      case 'refresh_profile_status':
      case 'get_service_status':
        return statusFor(args.profileId);
      case 'get_live_logs':
        return clone(state.liveLogs[args.profileId] ?? []);
      case 'get_history_logs':
        return clone(state.historyLogs[args.profileId] ?? []);
      case 'clear_live_logs':
        state.liveLogs[args.profileId] = [];
        return null;
      case 'export_logs':
        state.exported.push({
          profileId: args.profileId,
          destination: args.destination,
        });
        return args.destination;
      case 'get_connection_info': {
        const p = state.profiles.find((x: AnyRecord) => x.id === args.profileId);
        if (!p) fail('profile_not_found', '配置不存在');
        return {
          apiEndpoint: `http://${p.apiAddress}:${p.apiPort}`,
          consoleUrl: `http://${p.consoleAddress}:${p.consolePort}`,
          rootUser: p.rootUser,
          rootPassword: 'MockPass12345',
          apiAddress: p.apiAddress,
          apiPort: p.apiPort,
          consoleAddress: p.consoleAddress,
          consolePort: p.consolePort,
          serverVersion: p.serverVersion,
        };
      }
      case 'open_console':
      case 'open_external':
        return null;
      case 'get_available_space':
        return 100 * 1024 * 1024 * 1024;
      case 'complete_onboarding':
        state.settings.onboardingCompleted = Boolean(args.completed);
        return clone(state.settings);
      case 'finish_exit':
        state.exitResult = { stopServer: Boolean(args.stopServer) };
        (window as AnyRecord).__EXIT_RESULT__ = state.exitResult;
        return null;
      default:
        fail('unknown_command', `mock backend: unknown command ${cmd}`);
    }
  };

  const listen = async (
    event: string,
    handler: (payload: unknown) => void,
  ): Promise<() => void> => {
    listeners[event] = [...(listeners[event] ?? []), handler];
    return () => {
      listeners[event] = (listeners[event] ?? []).filter((f) => f !== handler);
    };
  };

  (window as AnyRecord).__MINIO_DESKTOP_BACKEND__ = { invoke, listen };
  (window as AnyRecord).__MOCK_STATE__ = state;
}
