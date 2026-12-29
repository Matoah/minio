import { test as base, type Page } from '@playwright/test';
import { mockBackendInit, type MockBackendConfig } from './mock-backend';

/* eslint-disable react-hooks/rules-of-hooks -- Playwright fixture callback parameter is literally named `use` */
export const test = base.extend<{ backendConfig: MockBackendConfig }>({
  backendConfig: [{}, { option: true }],
  page: async ({ page, backendConfig }, use) => {
    await page.addInitScript(mockBackendInit, backendConfig);
    await page.goto('/');
    await use(page);
  },
});

/* eslint-enable react-hooks/rules-of-hooks */
export const expect = base.expect;

export const seedProfiles = [
  {
    id: 'p-dev',
    name: '本地开发',
    description: '个人开发环境',
    dataPath: '/Users/test/MinIO-Data/dev',
    apiPort: 9000,
    consolePort: 9001,
  },
  {
    id: 'p-test',
    name: '本地测试',
    description: '测试环境',
    dataPath: '/Users/test/MinIO-Data/test',
    apiPort: 9100,
    consolePort: 9101,
  },
];

export type { MockBackendConfig };
export { mockBackendInit };
export type { Page };
