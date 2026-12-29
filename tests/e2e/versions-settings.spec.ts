import { seedProfiles, test, expect, type MockBackendConfig } from './fixtures';

test.use({
  backendConfig: {
    onboardingCompleted: true,
    profiles: seedProfiles,
  } satisfies MockBackendConfig,
});

test.describe('Server 版本管理', () => {
  test('展示已安装版本、来源、SHA-256 与校验状态', async ({ page }) => {
    await page.getByTestId('nav-versions').click();
    await expect(page.getByTestId('versions-page')).toBeVisible();
    await expect(page.getByTestId('versions-page')).toContainText('RELEASE.2025-09-07T16-13-09Z');
    await expect(page.getByTestId('versions-page')).toContainText('arm64');
    await expect(page.getByTestId('versions-page')).toContainText('7c3b3039b76e55a1b80935848ed83998d5e8d317374f87851f46a019ff5c0aa4');
    await expect(page.getByTestId('installed-RELEASE.2025-09-07T16-13-09Z')).toContainText('校验通过');
  });

  test('移除版本前需确认，且被配置引用时后端拒绝', async ({ page }) => {
    await page.getByTestId('nav-versions').click();
    await page.getByTestId('remove-RELEASE.2025-09-07T16-13-09Z').click();
    await expect(page.getByTestId('confirm-dialog')).toContainText('不会删除任何配置或对象数据目录');
    await page.getByTestId('confirm-dialog-confirm').click();
    await expect(page.getByTestId('toast').filter({ hasText: '正在使用该版本' }).first()).toBeVisible();
  });

  test('重新校验已安装 Server', async ({ page }) => {
    await page.getByTestId('nav-versions').click();
    await page.getByTestId('audit-servers').click();
    await expect(page.getByTestId('toast').filter({ hasText: '所有已安装二进制检查通过' }).first()).toBeVisible();
  });
});

test.describe('设置', () => {
  test('修改退出行为与日志保留天数并保存', async ({ page }) => {
    await page.getByTestId('nav-settings').click();
    await expect(page.getByTestId('settings-page')).toBeVisible();
    await expect(page.getByTestId('settings-page')).toContainText('macOS Keychain');
    await page.getByTestId('settings-exit-behavior').selectOption('keep');
    await page.getByTestId('settings-log-retention').fill('30');
    await page.getByTestId('save-settings').click();
    await expect(page.getByTestId('toast').filter({ hasText: '设置已保存' }).first()).toBeVisible();
  });

  test('非法设置值被后端拒绝并提示', async ({ page }) => {
    await page.getByTestId('nav-settings').click();
    await page.getByTestId('settings-log-retention').fill('0');
    await page.getByTestId('save-settings').click();
    await expect(page.getByTestId('toast').filter({ hasText: '1 - 365' }).first()).toBeVisible();
  });

  test('关闭主窗口可选择隐藏窗口并显示菜单栏图标', async ({ page }) => {
    await page.getByTestId('nav-settings').click();
    await expect(page.getByTestId('settings-page')).toBeVisible();
    const select = page.getByTestId('settings-close-behavior');
    await select.selectOption('hideWithTray');
    await expect(page.getByTestId('settings-page')).toContainText('不显示 Dock 图标');
    await expect(page.getByTestId('settings-page')).toContainText('打开主窗体');
    await page.getByTestId('save-settings').click();
    await expect(page.getByTestId('toast').filter({ hasText: '设置已保存' }).first()).toBeVisible();
    const saved = await page.evaluate(
      () =>
        (window as unknown as { __MOCK_STATE__: { settings: { closeWindowBehavior: string } } })
          .__MOCK_STATE__.settings.closeWindowBehavior,
    );
    expect(saved).toBe('hideWithTray');
  });

  test('配置默认配置并选择托盘模式时保存组合设置', async ({ page }) => {
    await page.getByTestId('nav-settings').click();
    await expect(page.getByTestId('settings-page')).toContainText(
      '自动启动该配置并在菜单栏常驻',
    );
    await page.getByTestId('settings-default-profile').selectOption('p-test');
    await page.getByTestId('settings-close-behavior').selectOption('hideWithTray');
    await page.getByTestId('save-settings').click();
    await expect(page.getByTestId('toast').filter({ hasText: '设置已保存' }).first()).toBeVisible();
    const saved = await page.evaluate(() => {
      const state = (
        window as unknown as {
          __MOCK_STATE__: {
            settings: { defaultProfileId: string | null; closeWindowBehavior: string };
          };
        }
      ).__MOCK_STATE__;
      return {
        defaultProfileId: state.settings.defaultProfileId,
        closeWindowBehavior: state.settings.closeWindowBehavior,
      };
    });
    expect(saved).toEqual({ defaultProfileId: 'p-test', closeWindowBehavior: 'hideWithTray' });
  });

  test('登录启动与自动启动说明独立', async ({ page }) => {
    await page.getByTestId('nav-settings').click();
    await expect(page.getByTestId('settings-page')).toContainText('不等于启动 MinIO Server');
    await page.getByTestId('settings-login-start').check();
    await page.getByTestId('save-settings').click();
    await expect(page.getByTestId('toast').filter({ hasText: '设置已保存' }).first()).toBeVisible();
  });
});

test.describe('Server 未安装场景', () => {
  test.use({
    backendConfig: {
      onboardingCompleted: true,
      profiles: [],
      serverInstalled: false,
    } satisfies MockBackendConfig,
  });

  test('空状态引导新建配置', async ({ page }) => {
    await expect(page.getByTestId('empty-no-profiles')).toBeVisible();
    await page.getByTestId('empty-create-profile').click();
    await expect(page.getByTestId('create-profile-modal')).toBeVisible();
  });
});
