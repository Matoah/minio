// Shared TypeScript mirror of the Rust serde models (camelCase on the wire).

export type ServiceState =
  | 'notInstalled'
  | 'stopped'
  | 'starting'
  | 'running'
  | 'stopping'
  | 'abnormal'
  | 'configError';

export interface Profile {
  id: string;
  name: string;
  description: string;
  serverVersion: string;
  dataPath: string;
  apiAddress: string;
  apiPort: number;
  consoleAddress: string;
  consolePort: number;
  rootUser: string;
  rootPasswordRef: string;
  extraArgs: string[];
  envVars: Record<string, string>;
  autoStart: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface ProfileInput {
  name: string;
  description: string;
  serverVersion: string;
  dataPath: string;
  apiAddress: string;
  apiPort: number;
  consoleAddress: string;
  consolePort: number;
  rootUser: string;
  rootPassword?: string | null;
  extraArgs: string[];
  envVars: Record<string, string>;
  autoStart: boolean;
}

export interface ServiceStatus {
  profileId: string;
  state: ServiceState;
  pid: number | null;
  startedAt: string | null;
  message: string | null;
  suggestion: string | null;
  serverVersion: string | null;
  apiEndpoint: string;
  consoleUrl: string;
  healthy: boolean;
  otherRunningProfileId: string | null;
  lastExitAt: string | null;
}

export interface ProfileWithStatus {
  profile: Profile;
  status: ServiceStatus;
  hasCredential: boolean;
}

export interface CheckItem {
  id: string;
  label: string;
  ok: boolean;
  severity: 'ok' | 'warning' | 'error' | string;
  message: string;
  suggestion: string | null;
}

export interface ValidationReport {
  ok: boolean;
  checks: CheckItem[];
  canCreateDataDir: boolean;
}

export interface InstalledServer {
  id: string;
  version: string;
  architecture: string;
  binaryPath: string;
  source: string;
  checksum: string;
  verified: boolean;
  installedAt: string;
}

export interface CatalogEntry {
  version: string;
  label: string;
  source: string;
  license: string;
  notes: string;
  verified: boolean;
  installed: boolean;
  architecture: string;
  downloadSizeApproxBytes: number | null;
  supported: boolean;
  binaryUrl: string | null;
  sha256: string | null;
  /** Retired versions (e.g. AIStor builds that require a paid license) are
   * shown with an upgrade hint instead of a download button. */
  retired: boolean;
}

export interface DownloadProgress {
  version: string;
  architecture: string;
  phase: 'downloading' | 'verifying' | 'done' | 'error' | string;
  downloadedBytes: number;
  totalBytes: number | null;
  percent: number | null;
  message: string;
}

export interface LogEntry {
  seq: number;
  timestamp: string;
  stream: 'stdout' | 'stderr' | string;
  level: 'info' | 'warn' | 'error' | 'debug' | string;
  line: string;
}

export interface EnvironmentInfo {
  osVersion: string;
  osSupported: boolean;
  architecture: string;
  appDataDir: string;
  appDataDirWritable: boolean;
  credentialBackend: string;
  loginStartRegistered: boolean;
  minimumMacos: string;
  firstRun: boolean;
}

export type ExitBehavior = 'ask' | 'stop' | 'keep';
export type CloseWindowBehavior = 'hide' | 'hideWithTray' | 'quit';

export interface AppSettings {
  selectedProfileId: string | null;
  defaultProfileId: string | null;
  exitBehavior: ExitBehavior;
  closeWindowBehavior: CloseWindowBehavior;
  loginStart: boolean;
  logRetentionDays: number;
  statusCheckIntervalSecs: number;
  onboardingCompleted: boolean;
  notificationsEnabled: boolean;
}

export interface ProfileTemplate {
  id: string;
  name: string;
  description: string;
  apiAddress: string;
  apiPort: number;
  consoleAddress: string;
  consolePort: number;
  warning: string | null;
}

export interface ConnectionInfo {
  apiEndpoint: string;
  consoleUrl: string;
  rootUser: string;
  rootPassword: string | null;
  apiAddress: string;
  apiPort: number;
  consoleAddress: string;
  consolePort: number;
  serverVersion: string;
}

export interface AppError {
  code: string;
  message: string;
  suggestion: string | null;
}
