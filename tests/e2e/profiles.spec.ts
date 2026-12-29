import { seedProfiles, test, expect, type MockBackendConfig } from './fixtures';

test.use({
  backendConfig: {
    onboardingCompleted: true,
    profiles: seedProfiles,
  } satisfies MockBackendConfig,
});

test.describe('配置管理', () => {
  test('展示多套配置，切换配置显示对应详情', async ({ page }) => {
    await expect(page.getByTestId('app-shell')).toBeVisible();
    await expect(page.getByTestId('profile-item-本地开发')).toBeVisible();
    await expect(page.getByTestId('profile-item-本地测试')).toBeVisible();
    await expect(page.getByTestId('detail-title')).toHaveText('本地开发');
    await expect(page.getByTestId('api-endpoint')).toHaveText('http://127.0.0.1:9000');
    await expect(page.getByTestId('console-url')).toHaveText('http://127.0.0.1:9001');

    await page.getByTestId('profile-item-本地测试').click();
    await expect(page.getByTestId('detail-title')).toHaveText('本地测试');
    await expect(page.getByTestId('api-endpoint')).toHaveText('http://127.0.0.1:9100');
  });

  test('新建配置：校验、局域网风险提示、保存后出现在列表', async ({ page }) => {
    await page.getByTestId('new-profile').click();
    await expect(page.getByTestId('create-profile-modal')).toBeVisible();
    // Save disabled initially (empty name / password)
    await expect(page.getByTestId('save-profile')).toBeDisabled();

    await page.getByTestId('input-name').fill('演示环境');
    await page.getByTestId('input-data-path').fill('/Users/test/MinIO-Data/demo');
    await page.getByTestId('input-root-password').fill('StrongPass123');
    await expect(page.getByTestId('save-profile')).toBeEnabled({ timeout: 4000 });
    await page.getByTestId('save-profile').click();

    await expect(page.getByTestId('create-profile-modal')).not.toBeVisible();
    await expect(page.getByTestId('profile-item-演示环境')).toBeVisible();
    await expect(page.getByTestId('detail-title')).toHaveText('演示环境');
  });

  test('新建配置时重复名称被拦截', async ({ page }) => {
    await page.getByTestId('new-profile').click();
    await page.getByTestId('input-name').fill('本地开发');
    await page.getByTestId('input-data-path').fill('/Users/test/MinIO-Data/dup');
    await page.getByTestId('input-root-password').fill('StrongPass123');
    await expect(page.getByTestId('check-name_duplicate')).toBeVisible({ timeout: 4000 });
    await expect(page.getByTestId('save-profile')).toBeDisabled();
  });

  test('选择局域网模板时显示风险提示', async ({ page }) => {
    await page.getByTestId('new-profile').click();
    await expect(page.getByTestId('lan-warning')).toHaveCount(0);
    await page.getByText(/局域网共享/).click();
    await expect(page.getByTestId('lan-warning')).toBeVisible();
    await expect(page.getByTestId('lan-warning')).toContainText('局域网暴露风险');
    // Reset ports template still shows warning when address is 0.0.0.0
    await page.getByTestId('input-api-address').fill('127.0.0.1');
    await page.getByTestId('input-console-address').fill('127.0.0.1');
    await expect(page.getByTestId('lan-warning')).toHaveCount(0);
  });

  test('校验数据目录冲突与非法端口', async ({ page }) => {
    await page.getByTestId('new-profile').click();
    await page.getByTestId('input-name').fill('冲突配置');
    await page.getByTestId('input-data-path').fill('/Users/test/MinIO-Data/dev');
    await page.getByTestId('input-root-password').fill('StrongPass123');
    await expect(page.getByTestId('check-data_path_conflict')).toBeVisible({ timeout: 4000 });
    await expect(page.getByTestId('save-profile')).toBeDisabled();

    await page.getByTestId('input-data-path').fill('/Users/test/MinIO-Data/ok');
    await page.getByTestId('input-api-port').fill('70000');
    await expect(page.getByTestId('check-api_address')).toBeVisible({ timeout: 4000 });
    await expect(page.getByTestId('save-profile')).toBeDisabled();
  });

  test('编辑配置并保存', async ({ page }) => {
    await page.getByTestId('edit-profile').click();
    await expect(page.getByTestId('edit-profile-modal')).toBeVisible();
    await page.getByTestId('input-description').fill('更新后的描述');
    await expect(page.getByTestId('save-profile')).toBeEnabled({ timeout: 4000 });
    await page.getByTestId('save-profile').click();
    await expect(page.getByTestId('edit-profile-modal')).not.toBeVisible();
    await expect(page.getByTestId('profile-detail')).toContainText('更新后的描述');
  });

  test('复制配置生成独立数据目录', async ({ page }) => {
    await page.getByTestId('duplicate-profile').click();
    await expect(page.getByTestId('detail-title')).toHaveText('本地开发 副本');
    await expect(page.getByTestId('profile-item-本地开发 副本')).toBeVisible();
    const body = await page.getByTestId('profile-detail').innerText();
    expect(body).toContain('/Users/test/MinIO-Data/dev-副本');
  });

  test('删除配置需确认，且提示保留数据目录', async ({ page }) => {
    await page.getByTestId('delete-profile').click();
    const dialog = page.getByTestId('confirm-dialog');
    await expect(dialog).toBeVisible();
    await expect(dialog).toContainText('不会删除数据目录');
    await expect(dialog).toContainText('/Users/test/MinIO-Data/dev');
    await page.getByTestId('confirm-dialog-confirm').click();
    await expect(page.getByTestId('confirm-dialog')).not.toBeVisible();
    await expect(page.getByTestId('profile-item-本地开发')).toHaveCount(0);
    // Remaining profile gets selected automatically
    await expect(page.getByTestId('detail-title')).toHaveText('本地测试');
  });

  test('搜索与排序配置', async ({ page }) => {
    await page.getByTestId('profile-search').fill('测试');
    await expect(page.getByTestId('profile-item-本地开发')).toHaveCount(0);
    await expect(page.getByTestId('profile-item-本地测试')).toBeVisible();
    await page.getByTestId('profile-search').fill('');
    await page.getByTestId('profile-sort').selectOption('port');
    const items = page.locator('[data-testid^="profile-item-"]');
    await expect(items.nth(0)).toContainText('本地开发');
    await expect(items.nth(1)).toContainText('本地测试');
  });
});
