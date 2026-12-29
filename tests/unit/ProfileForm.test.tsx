import { describe, expect, it, vi, beforeEach } from 'vitest';
import { render, screen, waitFor, fireEvent } from '@testing-library/react';
import { ProfileForm } from '../../src/components/ProfileForm';
import type { CatalogEntry, ProfileTemplate } from '../../src/types';

const catalog: CatalogEntry[] = [
  {
    version: 'RELEASE.2025-09-07T16-13-09Z',
    label: 'MinIO Server (最新)',
    source: 'MinIO 官方下载源',
    license: 'GNU AGPLv3',
    notes: '',
    verified: true,
    installed: true,
    architecture: 'arm64',
    downloadSizeApproxBytes: null,
    supported: true,
    binaryUrl: 'https://example.invalid/minio',
    sha256: 'a'.repeat(64),
    retired: false,
  },
];

const templates: ProfileTemplate[] = [
  {
    id: 'local-dev',
    name: '本地开发',
    description: 'dev',
    apiAddress: '127.0.0.1',
    apiPort: 9000,
    consoleAddress: '127.0.0.1',
    consolePort: 9001,
    warning: null,
  },
  {
    id: 'lan',
    name: '局域网共享',
    description: 'lan',
    apiAddress: '0.0.0.0',
    apiPort: 9000,
    consoleAddress: '0.0.0.0',
    consolePort: 9001,
    warning: '风险提示',
  },
];

function installMockBackend() {
  const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    if (cmd === 'validate_profile_input') {
      const input = args?.input as { name?: string; rootPassword?: string | null };
      const checks = [] as Array<Record<string, unknown>>;
      const name = (input.name ?? '').trim();
      checks.push({
        id: 'name',
        label: '配置名称',
        ok: name.length > 0,
        severity: name.length > 0 ? 'ok' : 'error',
        message: name.length > 0 ? '配置名称有效' : '配置名称不能为空',
        suggestion: name.length > 0 ? null : '请填写名称',
      });
      const pw = input.rootPassword ?? '';
      const pwOk = pw.length >= 8;
      checks.push({
        id: 'root_password',
        label: 'Root 密码',
        ok: pwOk,
        severity: pwOk ? 'ok' : 'error',
        message: pwOk ? '已填写' : '尚未设置 Root 密码',
        suggestion: pwOk ? null : '请设置 Root 密码',
      });
      return { ok: checks.every((c) => c.severity !== 'error'), checks, canCreateDataDir: false };
    }
    if (cmd === 'create_profile') {
      return { id: 'new-id', ...(args?.input as object) };
    }
    if (cmd === 'get_available_space') return 1024 * 1024 * 1024;
    return null;
  });
  (window as unknown as { __MINIO_DESKTOP_BACKEND__: unknown }).__MINIO_DESKTOP_BACKEND__ = {
    invoke,
    listen: async () => () => undefined,
  };
  return invoke;
}

describe('ProfileForm', () => {
  beforeEach(() => {
    installMockBackend();
  });

  it('shows LAN risk warning when template switches to 0.0.0.0', async () => {
    render(
      <ProfileForm
        profile={null}
        templates={templates}
        catalog={catalog}
        onSaved={() => undefined}
        onCancel={() => undefined}
      />,
    );
    await waitFor(() => expect(screen.getByTestId('input-api-address')).toHaveValue('127.0.0.1'));
    expect(screen.queryByTestId('lan-warning')).not.toBeInTheDocument();
    fireEvent.click(screen.getByText(/局域网共享/));
    await waitFor(() => expect(screen.getByTestId('lan-warning')).toBeInTheDocument());
  });

  it('disables save until validation passes and submits when valid', async () => {
    const onSaved = vi.fn();
    render(
      <ProfileForm
        profile={null}
        templates={templates}
        catalog={catalog}
        onSaved={onSaved}
        onCancel={() => undefined}
      />,
    );
    // Wait for auto-validation to run on empty form
    await waitFor(() => expect(screen.getByTestId('save-profile')).toBeDisabled());
    fireEvent.change(screen.getByTestId('input-name'), { target: { value: '我的配置' } });
    fireEvent.change(screen.getByTestId('input-data-path'), { target: { value: '/tmp/minio-test-data' } });
    fireEvent.change(screen.getByTestId('input-root-password'), { target: { value: 'StrongPass123' } });
    await waitFor(() => expect(screen.getByTestId('save-profile')).toBeEnabled(), {
      timeout: 2000,
    });
    fireEvent.click(screen.getByTestId('save-profile'));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
  });

  it('toggles password visibility', async () => {
    render(
      <ProfileForm
        profile={null}
        templates={templates}
        catalog={catalog}
        onSaved={() => undefined}
        onCancel={() => undefined}
      />,
    );
    const input = screen.getByTestId('input-root-password');
    expect(input).toHaveAttribute('type', 'password');
    fireEvent.click(screen.getByTestId('toggle-password'));
    expect(input).toHaveAttribute('type', 'text');
  });
});
