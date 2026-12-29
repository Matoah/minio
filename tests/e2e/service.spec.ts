import { seedProfiles, test, expect, type MockBackendConfig } from './fixtures';

test.use({
  backendConfig: {
    onboardingCompleted: true,
    profiles: seedProfiles,
  } satisfies MockBackendConfig,
});

test.describe('服务管理', () => {
  test('启动服务：通过检查 → 运行中 → 显示地址、PID 与 uptime', async ({ page }) => {
    await page.getByTestId('start-profile').click();
    await expect(page.getByTestId('state-badge')).toContainText('运行中', { timeout: 6000 });
    await expect(page.getByTestId('api-endpoint')).toHaveText('http://127.0.0.1:9000');
    await expect(page.getByTestId('profile-detail')).toContainText('PID');
    await expect(page.getByTestId('profile-detail')).toContainText('已运行');
    // Stop button appears, start hidden
    await expect(page.getByTestId('stop-profile')).toBeVisible();
    await expect(page.getByTestId('start-profile')).toHaveCount(0);
  });

  test('停止与重启服务', async ({ page }) => {
    await page.getByTestId('start-profile').click();
    await expect(page.getByTestId('state-badge')).toContainText('运行中', { timeout: 6000 });

    await page.getByTestId('restart-profile').click();
    await expect(page.getByTestId('state-badge')).toContainText('运行中', { timeout: 8000 });
    await expect(page.getByTestId('toast').filter({ hasText: '已重启' })).toBeVisible();

    await page.getByTestId('stop-profile').click();
    await expect(page.getByTestId('state-badge')).toContainText('已停止', { timeout: 6000 });
    await expect(page.getByTestId('start-profile')).toBeVisible();
  });

  test('运行日志：实时输出、搜索、级别筛选、清空视图', async ({ page }) => {
    await page.getByTestId('start-profile').click();
    await expect(page.getByTestId('state-badge')).toContainText('运行中', { timeout: 6000 });
    await page.getByTestId('tab-logs').click();
    const logView = page.getByTestId('log-view');
    await expect(logView).toContainText('First-time cluster setup completed');
    await expect(logView).toContainText('API: http://127.0.0.1:9000');
    await expect(logView).toContainText('WebUI: http://127.0.0.1:9001');

    // Keyword search
    await page.getByTestId('log-search').fill('WebUI');
    await expect(logView).toContainText('WebUI');
    await expect(logView).not.toContainText('First-time cluster setup');

    // Clear search, filter by level
    await page.getByTestId('log-search').fill('');
    await page.getByTestId('log-level-error').click();
    await expect(logView).toContainText('没有匹配当前筛选条件的日志');
    await page.getByTestId('log-level-error').click();

    // Pause and resume
    await page.getByTestId('log-pause').click();
    await expect(page.getByTestId('log-pause')).toHaveText('继续滚动');
    await page.getByTestId('log-pause').click();
    await expect(page.getByTestId('log-pause')).toHaveText('暂停滚动');

    // Clear current view (running, so it waits for new output again)
    await page.getByTestId('log-clear').click();
    await expect(logView).toContainText('等待 Server 输出日志');
  });

  test('导出日志：先展示敏感信息提醒，再调用导出', async ({ page }) => {
    await page.getByTestId('start-profile').click();
    await expect(page.getByTestId('state-badge')).toContainText('运行中', { timeout: 6000 });
    await page.getByTestId('tab-logs').click();
    await page.getByTestId('log-export').click();
    await expect(page.getByTestId('export-warning')).toContainText('不包含敏感信息');
    await page.getByTestId('export-path').fill('/tmp/minio-exported-logs.txt');
    await page.getByTestId('export-confirm').click();
    await expect(page.getByTestId('toast').filter({ hasText: '日志已导出' })).toBeVisible();
  });

  test('单实例模式：已有一个运行实例时，另一配置启动被检查阻止', async ({ page }) => {
    await page.getByTestId('start-profile').click();
    await expect(page.getByTestId('state-badge')).toContainText('运行中', { timeout: 6000 });
    await page.getByTestId('profile-item-本地测试').click();
    await expect(page.getByTestId('detail-title')).toHaveText('本地测试');
    await page.getByTestId('start-profile').click();
    await expect(page.getByTestId('start-check-card')).toBeVisible();
    await expect(page.getByTestId('check-single_instance')).toContainText('MVP 仅支持单实例运行');
  });

});

test.describe('启动失败与外部场景', () => {
  test.use({
    backendConfig: {
      onboardingCompleted: true,
      profiles: seedProfiles,
      apiPortOccupied: true,
    } satisfies MockBackendConfig,
  });

  test('API 端口被占用时展示检查结果与建议端口，不会自动杀进程', async ({ page }) => {
    await page.getByTestId('start-profile').click();
    await expect(page.getByTestId('start-check-card')).toBeVisible();
    await expect(page.getByTestId('check-api_port')).toContainText('已被占用');
    await expect(page.getByTestId('check-api_port')).toContainText('建议改用端口 9002');
    await expect(page.getByTestId('state-badge')).toContainText('已停止');
  });
});

test.describe('启动后立即退出', () => {
  test.use({
    backendConfig: {
      onboardingCompleted: true,
      profiles: seedProfiles,
      startFails: 'listen tcp 127.0.0.1:9000: bind: address already in use',
    } satisfies MockBackendConfig,
  });

  test('展示异常状态、诊断建议与错误日志', async ({ page }) => {
    await page.getByTestId('start-profile').click();
    // start fails inside start() after preflight passes
    await expect(page.getByTestId('toast').filter({ hasText: '启动后立即退出' }).first()).toBeVisible({
      timeout: 5000,
    });
    await page.getByTestId('tab-logs').click();
    await expect(page.getByTestId('log-view')).toContainText('bind: address already in use');
    await page.getByTestId('tab-diagnostics').click();
    await page.getByTestId('run-diagnostics').click();
    await expect(
      page.getByTestId('tab-diagnostics-panel').getByTestId('check-api_port'),
    ).toBeVisible();
  });
});

test.describe('停止超时', () => {
  test.use({
    backendConfig: {
      onboardingCompleted: true,
      profiles: seedProfiles,
      stopTimesOut: true,
    } satisfies MockBackendConfig,
  });

  test('停止超时后允许二次确认强制结束', async ({ page }) => {
    await page.getByTestId('start-profile').click();
    await expect(page.getByTestId('state-badge')).toContainText('运行中', { timeout: 6000 });
    await page.getByTestId('stop-profile').click();
    await expect(page.getByTestId('toast').filter({ hasText: '停止超时' }).first()).toBeVisible({ timeout: 5000 });
    // Force kill button appears in stopping state
    await expect(page.getByTestId('force-kill-profile')).toBeVisible();
    await page.getByTestId('force-kill-profile').click();
    await expect(page.getByTestId('confirm-dialog')).toContainText('SIGKILL');
    await page.getByTestId('confirm-dialog-confirm').click();
    await expect(page.getByTestId('state-badge')).toContainText('已停止', { timeout: 5000 });
  });
});
