import { describe, expect, it, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { SettingsPage } from '../../src/pages/SettingsPage';
import type { AppSettings } from '../../src/types';

const settings: AppSettings = {
  selectedProfileId: null,
  defaultProfileId: null,
  exitBehavior: 'ask',
  closeWindowBehavior: 'hide',
  loginStart: false,
  logRetentionDays: 14,
  statusCheckIntervalSecs: 8,
  onboardingCompleted: true,
  notificationsEnabled: true,
};

function installMockBackend() {
  const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    if (cmd === 'update_settings') {
      return { ...settings, ...(args?.settings as Partial<AppSettings>) };
    }
    return null;
  });
  (window as unknown as { __MINIO_DESKTOP_BACKEND__: unknown }).__MINIO_DESKTOP_BACKEND__ = {
    invoke,
    listen: async () => () => undefined,
  };
  return invoke;
}

describe('SettingsPage', () => {
  beforeEach(() => {
    installMockBackend();
  });

  it('explains tray launch behavior for default profile', () => {
    render(
      <SettingsPage
        settings={settings}
        profiles={[]}
        environment={null}
        onSaved={() => undefined}
        onToast={() => undefined}
      />,
    );
    const page = screen.getByTestId('settings-page');
    expect(page).toHaveTextContent('应用启动后默认选中的配置');
    expect(page).toHaveTextContent('隐藏窗口并显示菜单栏图标');
  });

  it('exposes hide-with-tray close behavior and saves it', async () => {
    const invoke = installMockBackend();
    const onSaved = vi.fn();
    render(
      <SettingsPage
        settings={settings}
        profiles={[]}
        environment={null}
        onSaved={onSaved}
        onToast={() => undefined}
      />,
    );
    const select = screen.getByTestId('settings-close-behavior');
    fireEvent.change(select, { target: { value: 'hideWithTray' } });
    expect(screen.getByTestId('settings-page')).toHaveTextContent('不显示 Dock 图标');
    expect(screen.getByTestId('settings-page')).toHaveTextContent('打开主窗体');
    fireEvent.click(screen.getByTestId('save-settings'));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        'update_settings',
        expect.objectContaining({
          settings: expect.objectContaining({ closeWindowBehavior: 'hideWithTray' }),
        }),
      ),
    );
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
  });
});
