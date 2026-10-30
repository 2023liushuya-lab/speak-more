import { expect, test } from '@playwright/test';

test.use({
  baseURL: 'http://127.0.0.1:5326',
  channel: process.env.SPEAK_MORE_USE_SYSTEM_CHROME ? 'chrome' : undefined,
  colorScheme: 'light',
});

test('a candidate is saved and checked once before replacing the working service', async ({
  page,
}) => {
  await page.goto('/e2e/fixtures/product-setup.html?view=service');
  await page.getByRole('combobox', { name: /文字整理/ }).selectOption('custom');
  await expect(page.getByLabel('服务地址', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: '查看当前服务', exact: true }).click();
  await expect(page.getByTestId('active')).toHaveText('deepseek');
  await page.getByLabel('服务地址', { exact: true }).fill('https://api.example.test/v1');
  await page.getByLabel('模型', { exact: true }).fill('rejected-model');
  await page.getByLabel('API Key', { exact: true }).fill('synthetic-replacement');
  await page.getByRole('button', { name: /验证/ }).click();
  await expect(page.getByTestId('checks')).toHaveText('1');
  await expect(page.getByTestId('saved-draft')).toHaveText('true');
  await expect(page.getByTestId('ready')).toHaveText('false');
  await expect(page.getByText('连接超时，请检查网络后重试。', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: '查看当前服务', exact: true }).click();
  await expect(page.getByTestId('active')).toHaveText('deepseek');
  await page.getByLabel('模型', { exact: true }).fill('working-model');
  await page.getByRole('button', { name: /验证/ }).click();
  await expect(page.getByTestId('checks')).toHaveText('2');
  await expect(page.getByTestId('ready')).toHaveText('true');
  await expect(page.getByText('已完成', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: '查看当前服务', exact: true }).click();
  await expect(page.getByTestId('active')).toHaveText('custom');
  await page.getByLabel('模型', { exact: true }).fill('changed-after-check');
  await expect(page.getByTestId('ready')).toHaveText('false');
});

test('local CLI uses the same single completion flow without a model request', async ({ page }) => {
  await page.goto('/e2e/fixtures/product-setup.html?view=service');
  await page.getByRole('combobox', { name: /文字整理/ }).selectOption('local-codex');
  await page.getByRole('button', { name: '验证', exact: true }).click();
  await expect(page.getByTestId('ready')).toHaveText('true');
  await expect(page.getByTestId('checks')).toHaveText('0');
  await expect(page.getByRole('button', { name: '已完成', exact: true })).toBeDisabled();
  await page.getByRole('button', { name: '查看当前服务', exact: true }).click();
  await expect(page.getByTestId('active')).toHaveText('local-codex');
});

test('a downloaded local model has only one check and use step', async ({ page }) => {
  await page.goto('/e2e/fixtures/product-setup.html?view=model');
  await page.getByRole('combobox', { name: '运行方式', exact: true }).selectOption('local');
  await page.getByRole('button', { name: '下载模型 ↓', exact: true }).click();
  const check = page.getByRole('button', { name: '验证', exact: true });
  await expect(check).toBeEnabled();
  await check.click();
  await expect(page.getByTestId('ready')).toHaveText('true');
  await expect(page.getByRole('button', { name: '确认使用', exact: true })).toHaveCount(0);
  await expect(page.getByText('待验证', { exact: true })).toHaveCount(0);
  await page.getByRole('button', { name: '查看当前服务', exact: true }).click();
  await expect(page.getByTestId('active')).toHaveText('experimental-sensevoice');
});

test('a service preset asks only for its key and retains advanced saved settings', async ({
  page,
}) => {
  await page.goto('/e2e/fixtures/product-setup.html?view=service');
  await page.getByRole('combobox', { name: /文字整理/ }).selectOption('deepseek');
  await expect(page.getByLabel('API Key', { exact: true })).toBeVisible();
  await expect(page.getByLabel('服务地址', { exact: true })).toBeHidden();
  await expect(page.getByLabel('模型', { exact: true })).toBeHidden();
  await page.getByText('高级设置', { exact: true }).click();
  await expect(page.getByLabel('服务地址', { exact: true })).toHaveValue(
    'https://configured.example.test/v1',
  );
  await expect(page.getByLabel('模型', { exact: true })).toHaveValue('saved-custom-model');
});

test('custom setup explains a missing model before making a paid test request', async ({
  page,
}) => {
  await page.goto('/e2e/fixtures/product-setup.html?view=service');
  await page.getByRole('combobox', { name: /文字整理/ }).selectOption('custom');
  await page.getByLabel('服务地址', { exact: true }).fill('https://api.example.test/v1');
  await page.getByRole('button', { name: '验证', exact: true }).click();
  await expect(page.getByText('请在高级设置中填写模型名称。', { exact: true })).toBeVisible();
  await expect(page.getByTestId('checks')).toHaveText('0');
  await expect(page.getByTestId('ready')).toHaveText('false');
});

test('onboarding continue keeps a contrasting fill and label on hover', async ({ page }) => {
  await page.goto('/e2e/fixtures/product-setup.html');
  const next = page.getByRole('button', { name: '继续', exact: true });
  await expect(next).toBeEnabled();
  await next.hover();
  await next.evaluate(async (element) => {
    getComputedStyle(element).backgroundColor;
    await Promise.all(
      element.getAnimations().map((animation) => animation.finished.catch(() => {})),
    );
  });
  await expect
    .poll(() =>
      next.evaluate((element) => {
        const style = getComputedStyle(element);
        const rgb = (color: string) =>
          color
            .match(/[\d.]+/g)!
            .slice(0, 3)
            .map(Number);
        const background = rgb(style.backgroundColor);
        const foreground = rgb(style.color);
        return background.reduce(
          (sum, component, index) => sum + Math.abs(component - foreground[index]),
          0,
        );
      }),
    )
    .toBeGreaterThan(300);
});

test('saved secrets show a mask and reveal only on request without writes or clearing', async ({
  page,
}) => {
  await page.goto('/e2e/fixtures/product-setup.html?view=credential');
  const secret = page.getByLabel('SecretKey', { exact: true });
  await expect(secret).toHaveValue('');
  await expect(secret).toHaveAttribute('placeholder', '********');
  await expect(page.getByTestId('reads')).toHaveText('0');
  await expect(page.getByRole('button', { name: '清除', exact: true })).toHaveCount(0);
  await secret.click();
  await page.getByRole('button', { name: '显示', exact: true }).click();
  await expect(secret).toHaveAttribute('type', 'text');
  await expect(secret).toHaveValue('synthetic-saved-secret');
  await expect(page.getByTestId('reads')).toHaveText('1');
  await page.getByRole('button', { name: '隐藏', exact: true }).click();
  await expect(secret).toHaveValue('');
  await expect(secret).toHaveAttribute('placeholder', '********');
  await page.getByRole('button', { name: '离开输入框', exact: true }).click();
  await expect(page.getByTestId('writes')).toHaveText('0');
});

test('an old reveal response cannot replace a newly edited and saved secret', async ({ page }) => {
  await page.goto('/e2e/fixtures/product-setup.html?view=credential&deferred=1');
  const secret = page.getByLabel('SecretKey', { exact: true });
  await expect(secret).toBeEnabled();
  await page.getByRole('button', { name: '显示', exact: true }).click();
  await expect(page.getByTestId('reads')).toHaveText('1');
  await secret.fill('synthetic-replacement');
  await page.getByRole('button', { name: '离开输入框', exact: true }).click();
  await expect(page.getByTestId('writes')).toHaveText('1');
  await page.getByRole('button', { name: '完成旧读取', exact: true }).click();
  await expect(secret).toHaveValue('');
  await expect(secret).toHaveAttribute('type', 'password');
  await expect(secret).toHaveAttribute('placeholder', '********');
  await expect(page.getByRole('button', { name: '显示', exact: true })).toBeEnabled();
});

for (const stage of ['list', 'record']) {
  test(`local activation freezes the selector while ${stage} is pending`, async ({ page }) => {
    await page.goto(`/e2e/fixtures/product-setup.html?view=model&defer-selection=${stage}`);
    const mode = page.getByRole('combobox', { name: '运行方式', exact: true });
    await mode.selectOption('local');
    await page.getByRole('button', { name: '下载模型 ↓', exact: true }).click();
    await page.getByRole('button', { name: '验证', exact: true }).click();
    await expect(page.getByTestId('selection-pending')).toHaveText(stage);
    await expect(mode).toBeDisabled();
    await page.getByRole('button', { name: '完成待定选择', exact: true }).click();
    await expect(page.getByTestId('activations')).toHaveText('1');
    await expect(page.getByTestId('ready')).toHaveText('true');
    await expect(mode).toBeEnabled();
  });

  test(`a removed local setup cannot activate after pending ${stage} finishes`, async ({
    page,
  }) => {
    await page.goto(`/e2e/fixtures/product-setup.html?view=model&defer-selection=${stage}`);
    await page.getByRole('combobox', { name: '运行方式', exact: true }).selectOption('local');
    await page.getByRole('button', { name: '下载模型 ↓', exact: true }).click();
    await page.getByRole('button', { name: '验证', exact: true }).click();
    await expect(page.getByTestId('selection-pending')).toHaveText(stage);
    await page.getByRole('button', { name: '卸载配置表单', exact: true }).click();
    await page.getByRole('button', { name: '完成待定选择', exact: true }).click();
    await expect(page.getByTestId('selection-pending')).toHaveText('');
    await expect(page.getByTestId('activations')).toHaveText('0');
    await expect(page.getByTestId('ready')).toHaveText('false');
  });
}
