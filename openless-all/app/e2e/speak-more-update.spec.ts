import { expect, test } from '@playwright/test';

test.use({
  baseURL: 'http://127.0.0.1:5326',
  channel: process.env.SPEAK_MORE_USE_SYSTEM_CHROME ? 'chrome' : undefined,
});
test('only installs after explicit confirmation and shows release notes', async ({ page }) => {
  await page.goto('/e2e/fixtures/speak-more-update.html');
  await page.getByRole('button', { name: '检查更新' }).click();
  await expect(page.getByText('更新说明示例')).toBeVisible();
  await page.getByRole('button', { name: '稍后' }).click();
  await expect(page.locator('output')).toHaveText('0');
  await page.getByRole('button', { name: '检查更新' }).click();
  await page.getByRole('button', { name: '更新并重启' }).click();
  await expect(page.locator('output')).toHaveText('1');
});
test('leaves active dictation alone', async ({ page }) => {
  await page.goto('/e2e/fixtures/speak-more-update.html?phase=polishing');
  await page.getByRole('button', { name: '检查更新' }).click();
  await page.getByRole('button', { name: '更新并重启' }).click();
  await expect(page.getByRole('alert')).toContainText('语音输入结束后更新');
  await expect(page.locator('output')).toHaveText('0');
});
