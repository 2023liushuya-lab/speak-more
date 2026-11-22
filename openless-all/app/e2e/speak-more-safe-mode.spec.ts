import { expect, test } from '@playwright/test';

test.use({
  baseURL: 'http://127.0.0.1:5326',
  channel: process.env.SPEAK_MORE_USE_SYSTEM_CHROME ? 'chrome' : undefined,
});

test('safe mode surfaces sanitized crash summary and requires two-step confirmation before reset', async ({
  page,
}) => {
  await page.goto('/e2e/fixtures/speak-more-safe-mode.html');
  await expect(page.getByRole('heading', { name: /已进入安全模式/ })).toBeVisible();
  await expect(page.getByText(/连续异常 2 次/)).toBeVisible();

  await page.getByText('查看最近异常摘要').click();
  await expect(page.getByText(/simulated startup panic/)).toBeVisible();

  // First click opens inline confirmation without calling reset IPC yet.
  await page.getByRole('button', { name: '重置应用偏好（保留词典与 Prompt）' }).click();
  let state = JSON.parse((await page.getByTestId('safe-mode-state').textContent()) || '{}');
  expect(state.resets).toBe(0);

  await page.getByRole('button', { name: '确认重置偏好（先自动备份）' }).click();
  await expect(page.getByRole('status')).toContainText('词典与 Prompt 已保留');
  state = JSON.parse((await page.getByTestId('safe-mode-state').textContent()) || '{}');
  expect(state.resets).toBe(1);
});

test('safe mode download, log folder, and relaunch actions invoke expected recovery commands', async ({
  page,
}) => {
  await page.goto('/e2e/fixtures/speak-more-safe-mode.html');

  await page.getByRole('button', { name: '下载最新稳定版' }).click();
  await page.getByRole('button', { name: '打开日志目录' }).click();
  await page.getByRole('button', { name: '尝试正常重启' }).click();

  const state = JSON.parse((await page.getByTestId('safe-mode-state').textContent()) || '{}');
  expect(state.openedUrl).toBe('https://github.com/2023liushuya-lab/speak-more-downloads/releases');
  expect(state.openedLogs).toBe(1);
  expect(state.relaunches).toBe(1);
});
