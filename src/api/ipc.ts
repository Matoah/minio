import type {
  AppError,
  AppSettings,
  CatalogEntry,
  ConnectionInfo,
  EnvironmentInfo,
  InstalledServer,
  LogEntry,
  Profile,
  ProfileInput,
  ProfileTemplate,
  ProfileWithStatus,
  ServiceStatus,
  ValidationReport,
} from '../types';

/**
 * Bridge abstraction so the UI runs both inside Tauri (real IPC) and in a
 * plain browser (Playwright E2E + unit tests) via a mock backend installed on
 * `window.__MINIO_DESKTOP_BACKEND__`.
 */
export interface Backend {
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
  listen<T>(event: string, handler: (payload: T) => void): Promise<() => void>;
}

/**
 * Real Tauri runtime bridge via the official `@tauri-apps/api` modules. The
 * mock backend (installed on `window.__MINIO_DESKTOP_BACKEND__` by Playwright
 * or unit tests) always wins when present, so the same UI code runs in both.
 */
async function realInvoke<T>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> {
  const core = await import('@tauri-apps/api/core');
  return core.invoke<T>(cmd, args);
}

async function realListen<T>(
  event: string,
  handler: (payload: T) => void,
): Promise<() => void> {
  const ev = await import('@tauri-apps/api/event');
  const unlisten = await ev.listen<T>(event, (e) => handler(e.payload));
  return unlisten;
}

function getMockBackend(): Backend | undefined {
  return (window as unknown as { __MINIO_DESKTOP_BACKEND__?: Backend })
    .__MINIO_DESKTOP_BACKEND__;
}

function realBackend(): Backend {
  return {
    invoke: realInvoke,
    listen: realListen,
  };
}

export function getBackend(): Backend {
  return getMockBackend() ?? realBackend();
}

/** Normalise any thrown value into an AppError shape. */
export function toAppError(err: unknown): AppError {
  if (err && typeof err === 'object') {
    const maybe = err as Partial<AppError>;
    if (typeof maybe.message === 'string') {
      return {
        code: typeof maybe.code === 'string' ? maybe.code : 'unknown',
        message: maybe.message,
        suggestion: typeof maybe.suggestion === 'string' ? maybe.suggestion : null,
      };
    }
  }
  return { code: 'unknown', message: String(err), suggestion: null };
}

export async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await getBackend().invoke<T>(cmd, args);
  } catch (e) {
    throw toAppError(e);
  }
}

export async function listen<T>(
  event: string,
  handler: (payload: T) => void,
): Promise<() => void> {
  return getBackend().listen<T>(event, handler);
}

// ---- typed command wrappers ----

export const api = {
  environment: () => invoke<EnvironmentInfo>('get_environment_info'),
  listProfiles: () => invoke<ProfileWithStatus[]>('list_profiles'),
  getProfile: (id: string) => invoke<Profile>('get_profile', { id }),
  validateProfileInput: (input: ProfileInput, profileId: string | null) =>
    invoke<ValidationReport>('validate_profile_input', { input, profileId }),
  createProfile: (input: ProfileInput) => invoke<Profile>('create_profile', { input }),
  updateProfile: (id: string, input: ProfileInput) =>
    invoke<Profile>('update_profile', { id, input }),
  duplicateProfile: (id: string, newName?: string) =>
    invoke<Profile>('duplicate_profile', { id, newName: newName ?? null }),
  deleteProfile: (id: string) => invoke<void>('delete_profile', { id }),
  setSelectedProfile: (id: string) => invoke<void>('set_selected_profile', { id }),
  setDefaultProfile: (id: string | null) =>
    invoke<void>('set_default_profile', { id }),
  listTemplates: () => invoke<ProfileTemplate[]>('list_templates'),
  listCatalog: () => invoke<CatalogEntry[]>('list_catalog'),
  listInstalledServers: () => invoke<InstalledServer[]>('list_installed_servers'),
  installServer: (version: string) => invoke<void>('install_server', { version }),
  cancelInstall: (version: string) => invoke<void>('cancel_install', { version }),
  removeServer: (version: string, force: boolean) =>
    invoke<void>('remove_server', { version, force }),
  auditServers: () => invoke<Record<string, string>>('audit_servers'),
  getSettings: () => invoke<AppSettings>('get_settings'),
  updateSettings: (settings: AppSettings) =>
    invoke<AppSettings>('update_settings', { settings }),
  checkProfileStart: (profileId: string, allowCreateDataDir: boolean) =>
    invoke<ValidationReport>('check_profile_start', { profileId, allowCreateDataDir }),
  startProfile: (profileId: string, allowCreateDataDir: boolean) =>
    invoke<ServiceStatus>('start_profile', { profileId, allowCreateDataDir }),
  stopProfile: (profileId: string) => invoke<ServiceStatus>('stop_profile', { profileId }),
  restartProfile: (profileId: string, allowCreateDataDir: boolean) =>
    invoke<ServiceStatus>('restart_profile', { profileId, allowCreateDataDir }),
  forceKillProfile: (profileId: string) =>
    invoke<ServiceStatus>('force_kill_profile', { profileId }),
  refreshProfileStatus: (profileId: string) =>
    invoke<ServiceStatus>('refresh_profile_status', { profileId }),
  getServiceStatus: (profileId: string) =>
    invoke<ServiceStatus>('get_service_status', { profileId }),
  getLiveLogs: (profileId: string) => invoke<LogEntry[]>('get_live_logs', { profileId }),
  getHistoryLogs: (profileId: string, maxLines?: number) =>
    invoke<LogEntry[]>('get_history_logs', { profileId, maxLines: maxLines ?? null }),
  clearLiveLogs: (profileId: string) => invoke<void>('clear_live_logs', { profileId }),
  exportLogs: (profileId: string, destination: string) =>
    invoke<string>('export_logs', { profileId, destination }),
  connectionInfo: (profileId: string) =>
    invoke<ConnectionInfo>('get_connection_info', { profileId }),
  openConsole: (profileId: string) => invoke<string>('open_console', { profileId }),
  openExternal: (url: string) => invoke<void>('open_external', { url }),
  availableSpace: (path: string) => invoke<number | null>('get_available_space', { path }),
  completeOnboarding: (completed: boolean) =>
    invoke<AppSettings>('complete_onboarding', { completed }),
  finishExit: (stopServer: boolean) => invoke<void>('finish_exit', { stopServer }),
};

export const EVENTS = {
  status: 'service-status',
  log: 'service-log',
  download: 'download-progress',
  notify: 'app-notify',
  exitConfirm: 'exit-confirm',
} as const;

export interface LogEventPayload {
  profileId: string;
  entry: LogEntry;
}

export interface NotifyPayload {
  title: string;
  body: string;
}

export interface ExitConfirmPayload {
  profileId: string | null;
}
