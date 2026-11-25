import { expect, test, type Page } from '@playwright/test';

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

test('offers a manual download and can recheck after a download fails', async ({ page }) => {
  await page.goto('/e2e/fixtures/speak-more-update.html?downloadFailure');
  await page.getByRole('button', { name: '检查更新' }).click();
  await page.getByRole('button', { name: '更新并重启' }).click();
  await expect(page.getByRole('alert')).toContainText('网络连接中断');
  await expect(page.getByRole('button', { name: '手动下载' })).toBeVisible();
  await page.getByRole('button', { name: '重试' }).click();
  await expect(page.getByText('更新说明示例')).toBeVisible();
  await expect(page.locator('output')).toHaveText('0');
  await page.getByRole('button', { name: '更新并重启' }).click();
  await expect(page.locator('output')).toHaveText('1');
});

async function startSilentCheck(page: Page, scenario: string) {
  await page.clock.install({ time: new Date('2026-01-01T09:00:00Z') });
  await page.goto('/e2e/fixtures/speak-more-update.html?auto&' + scenario);
  await expect(page.getByRole('button', { name: '检查更新' })).toBeEnabled();
  await page.clock.pauseAt(new Date('2026-01-01T09:01:00Z'));
  await expect(page.locator('output')).toHaveAttribute('data-checks', '1');
}

test('a manual check shows the pending silent request and its result', async ({ page }) => {
  await startSilentCheck(page, 'deferred=current');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await page.getByRole('button', { name: '检查更新' }).click();
  await expect(page.getByRole('heading', { name: '正在检查更新' })).toBeVisible();
  await page.evaluate(() => window.dispatchEvent(new Event('fixture:finish-check')));
  await expect(page.getByRole('heading', { name: '已是最新版本' })).toBeVisible();
  await expect(page.locator('output')).toHaveAttribute('data-checks', '1');
});

test('a blocked silent offer retries once after one minute', async ({ page }) => {
  await startSilentCheck(page, 'deferred=offer&phase=polishing');
  await page.evaluate(() => window.dispatchEvent(new Event('fixture:finish-check')));
  const output = page.locator('output');
  await expect(output).toHaveAttribute('data-closed', '1');
  await page.clock.fastForward(59_999);
  await expect(output).toHaveAttribute('data-checks', '1');
  await page.clock.fastForward(1);
  await expect(output).toHaveAttribute('data-closed', '2');
  await page.clock.fastForward(60_000);
  await expect(output).toHaveAttribute('data-checks', '2');
  await expect(page.getByRole('dialog')).toHaveCount(0);
});
