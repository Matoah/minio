import { expect, test } from './fixtures';

test.describe('首次启动引导', () => {
  test('完整引导流程：环境检测 → 下载 Server → 创建配置 → 检查 → 启动', async ({ page }) => {
    await expect(page).toHaveTitle('MinIO');
    await expect(page.getByTestId('onboarding')).toContainText('欢迎使用 MinIO');
    await page.getByTestId('onboarding-next').click();

    await expect(page.getByTestId('onboarding-step-1')).toContainText('macOS 版本');
    await expect(page.getByTestId('onboarding-step-1')).toContainText('arm64');
    await page.getByTestId('onboarding-next').click();

    await expect(page.getByTestId('onboarding-step-2')).toContainText('RELEASE.2026-09-19T17-05-25Z');
    await expect(page.getByTestId('onboarding-step-2')).toContainText('AGPL-3.0-or-later');
    await page.getByTestId('onboarding-install').click();
    await expect(page.getByTestId('onboarding-install')).toBeDisabled();
    await expect(page.getByTestId('onboarding-step-2')).toContainText('已安装并通过校验', {
      timeout: 6000,
    });
    await page.getByTestId('onboarding-next').click();

    await expect(page.getByTestId('onboarding-step-3')).toBeVisible();
    await page.getByTestId('onboarding-name').fill('引导配置');
    await page.getByTestId('onboarding-data-path').fill('/tmp/minio-onboarding-data');
    await page.getByTestId('onboarding-root-password').fill('StrongPass123');
    await page.getByTestId('onboarding-create').click();

    await expect(page.getByTestId('onboarding-step-4')).toBeVisible();
    await expect(page.getByText('所有检查通过，可以启动。')).toBeVisible({ timeout: 4000 });
    await page.getByTestId('onboarding-start').click();
    await expect(page.getByTestId('onboarding-finish')).toBeVisible({ timeout: 6000 });
    await page.getByTestId('onboarding-finish').click();

    await expect(page.getByTestId('app-shell')).toBeVisible();
    await expect(page.locator('.titlebar-title')).toContainText('MinIO');
    await expect(page.getByTestId('profile-item-引导配置')).toBeVisible();
    await expect(page.getByTestId('state-badge')).toContainText('运行中');
  });

  test('环境检测展示系统信息', async ({ page }) => {
    await page.getByTestId('onboarding-next').click();
    await expect(page.getByTestId('onboarding-step-1')).toContainText('15.8.5');
    await expect(page.getByTestId('onboarding-step-1')).toContainText('arm64');
    await expect(page.getByTestId('onboarding-step-1')).toContainText('可读写');
  });
});
