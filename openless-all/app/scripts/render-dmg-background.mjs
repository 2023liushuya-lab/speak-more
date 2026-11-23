import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { chromium } from '@playwright/test';

const APP_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const DMG_CONFIG_PATH = resolve(APP_ROOT, 'src-tauri/tauri.macos.conf.json');
const LAYOUT_CONFIG_PATH = resolve(APP_ROOT, 'src-tauri/dmg/layout.json');
const OUTPUT_PNG_PATH = resolve(APP_ROOT, 'src-tauri/dmg/installer-background@2x.png');
const OUTPUT_TIFF_PATH = resolve(APP_ROOT, 'src-tauri/dmg/installer-background.tiff');

function escapeHtml(text) {
  return String(text)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

function loadDmgMetrics() {
  const macosConf = JSON.parse(readFileSync(DMG_CONFIG_PATH, 'utf8'));
  const dmg = macosConf.bundle?.macOS?.dmg;
  const layout = JSON.parse(readFileSync(LAYOUT_CONFIG_PATH, 'utf8'));
  if (!dmg?.windowSize || !dmg?.appPosition || !dmg?.applicationFolderPosition) {
    throw new Error('Missing DMG window or icon geometry in tauri.macos.conf.json');
  }
  return {
    width: dmg.windowSize.width,
    height: dmg.windowSize.height,
    appPosition: dmg.appPosition,
    applicationFolderPosition: dmg.applicationFolderPosition,
    iconSize: layout.iconSize,
    textSize: layout.textSize,
  };
}

export function buildDmgBackgroundHtml(metrics, { showGuides = false } = {}) {
  const { width, height, appPosition, applicationFolderPosition, iconSize } = metrics;
  const arrowCenterX = Math.round((appPosition.x + applicationFolderPosition.x) / 2);
  const arrowCenterY = Math.round((appPosition.y + applicationFolderPosition.y) / 2);
  const halfIcon = iconSize / 2;

  const guidesMarkup = showGuides
    ? `
      <div class="guide-box" style="left:${appPosition.x - halfIcon}px;top:${appPosition.y - halfIcon}px;width:${iconSize}px;height:${iconSize}px;">App ${iconSize}×${iconSize}</div>
      <div class="guide-label" style="left:${appPosition.x - 80}px;top:${appPosition.y + halfIcon + 4}px;width:160px;height:32px;">Speak More.app</div>
      <div class="guide-box" style="left:${applicationFolderPosition.x - halfIcon}px;top:${applicationFolderPosition.y - halfIcon}px;width:${iconSize}px;height:${iconSize}px;">Folder ${iconSize}×${iconSize}</div>
      <div class="guide-label" style="left:${applicationFolderPosition.x - 80}px;top:${applicationFolderPosition.y + halfIcon + 4}px;width:160px;height:32px;">Applications</div>
    `
    : '';

  return `<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <style>
    * {
      box-sizing: border-box;
      margin: 0;
      padding: 0;
    }
    html, body {
      width: ${width}px;
      height: ${height}px;
      overflow: hidden;
      font-family: -apple-system, BlinkMacSystemFont, "SF Pro Display", "PingFang SC", "Hiragino Sans GB", sans-serif;
      color: #1c1c1e;
      -webkit-font-smoothing: antialiased;
      text-rendering: optimizeLegibility;
    }
    .canvas {
      position: relative;
      width: ${width}px;
      height: ${height}px;
      background: linear-gradient(180deg, #faf9f6 0%, #f4f2ec 100%);
    }
    .header {
      position: absolute;
      top: 28px;
      left: 0;
      right: 0;
      text-align: center;
    }
    .title {
      font-size: 30px;
      font-weight: 700;
      letter-spacing: -0.03em;
      line-height: 1.15;
      color: #1c1c1e;
    }
    .subtitle {
      margin-top: 6px;
      font-size: 13.5px;
      font-weight: 400;
      line-height: 1.4;
      color: #57534e;
    }
    .drag-arrow {
      position: absolute;
      left: ${arrowCenterX - 36}px;
      top: ${arrowCenterY - 14}px;
      width: 72px;
      height: 28px;
      display: flex;
      align-items: center;
      justify-content: center;
    }
    .guide-card {
      position: absolute;
      left: 36px;
      top: 330px;
      width: ${width - 72}px;
      height: 156px;
      background: #ffffff;
      border: 1px solid #e4e1da;
      border-radius: 14px;
      box-shadow: 0 2px 10px rgba(28, 28, 30, 0.04);
      padding: 14px 20px;
      display: flex;
      flex-direction: column;
      justify-content: space-between;
    }
    .card-top {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 12px;
    }
    .card-heading {
      display: flex;
      align-items: center;
      gap: 8px;
      font-size: 13.5px;
      font-weight: 600;
      line-height: 1.3;
      color: #1c1c1e;
    }
    .amber-dot {
      width: 8px;
      height: 8px;
      border-radius: 999px;
      background: #d97706;
      flex: none;
    }
    .badge-pill {
      font-size: 11px;
      font-weight: 500;
      line-height: 1.2;
      color: #6e6a63;
      background: #f3f1ec;
      border-radius: 999px;
      padding: 3px 10px;
      white-space: nowrap;
    }
    .steps-grid {
      display: grid;
      grid-template-columns: repeat(3, 1fr);
      gap: 12px;
      margin-top: 2px;
    }
    .step-item {
      display: flex;
      align-items: flex-start;
      gap: 9px;
      background: #faf9f6;
      border: 1px solid #ece9e2;
      border-radius: 10px;
      padding: 9px 11px;
    }
    .step-num {
      width: 19px;
      height: 19px;
      border-radius: 999px;
      background: #1c1c1e;
      color: #ffffff;
      font-size: 11px;
      font-weight: 600;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      flex: none;
      margin-top: 1px;
    }
    .step-body {
      min-width: 0;
    }
    .step-title {
      font-size: 12.5px;
      font-weight: 600;
      line-height: 1.3;
      color: #1c1c1e;
    }
    .step-desc {
      margin-top: 2px;
      font-size: 11.5px;
      line-height: 1.35;
      color: #57534e;
    }
    .step-desc--warn {
      font-weight: 600;
      color: #b45309;
    }
    .card-footer {
      border-top: 1px solid #efece6;
      padding-top: 8px;
      display: flex;
      align-items: center;
      gap: 6px;
      font-size: 11px;
      line-height: 1.35;
      color: #78716c;
    }
    .cmd {
      font-family: "SF Mono", Menlo, Monaco, monospace;
      font-size: 10.5px;
      color: #3f3f46;
      background: #f4f3ef;
      border: 1px solid #e7e5df;
      padding: 2px 7px;
      border-radius: 5px;
      letter-spacing: -0.01em;
    }
    .guide-box {
      position: absolute;
      border: 1.5px dashed rgba(37, 99, 235, 0.7);
      background: rgba(37, 99, 235, 0.08);
      border-radius: 18px;
      display: flex;
      align-items: center;
      justify-content: center;
      font-size: 11px;
      font-weight: 600;
      color: #1d4ed8;
    }
    .guide-label {
      position: absolute;
      border: 1px dashed rgba(37, 99, 235, 0.55);
      background: rgba(37, 99, 235, 0.05);
      border-radius: 6px;
      display: flex;
      align-items: center;
      justify-content: center;
      font-size: 12px;
      color: #1d4ed8;
    }
  </style>
</head>
<body>
  <div class="canvas">
    <header class="header">
      <h1 class="title">Speak More</h1>
      <p class="subtitle">${escapeHtml('将 Speak More 拖入右侧 Applications 即可安装')}</p>
    </header>

    <div class="drag-arrow" aria-hidden="true">
      <svg width="72" height="28" viewBox="0 0 72 28" fill="none" xmlns="http://www.w3.org/2000/svg">
        <path d="M8 14H61" stroke="#8A867E" stroke-width="2" stroke-linecap="round"/>
        <path d="M51 6.5L62.5 14L51 21.5" stroke="#8A867E" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>
      </svg>
    </div>

    ${guidesMarkup}

    <section class="guide-card">
      <div class="card-top">
        <div class="card-heading">
          <span class="amber-dot"></span>
          <span>首次打开若提示“Apple 无法验证”？</span>
        </div>
        <span class="badge-pill">内测版未公证 · 仅首次需要</span>
      </div>

      <div class="steps-grid">
        <div class="step-item">
          <span class="step-num">1</span>
          <div class="step-body">
            <div class="step-title">弹窗点「完成」</div>
            <div class="step-desc step-desc--warn">勿点蓝色「移到废纸篓」</div>
          </div>
        </div>
        <div class="step-item">
          <span class="step-num">2</span>
          <div class="step-body">
            <div class="step-title">打开「系统设置」</div>
            <div class="step-desc">隐私与安全性 → 滑到底部</div>
          </div>
        </div>
        <div class="step-item">
          <span class="step-num">3</span>
          <div class="step-body">
            <div class="step-title">点「仍要打开」</div>
            <div class="step-desc">找到 Speak More 并输密码</div>
          </div>
        </div>
      </div>

      <div class="card-footer">
        <span>终端快捷放行（拖入后）：</span>
        <code class="cmd">xattr -dr com.apple.quarantine "/Applications/Speak More.app"</code>
      </div>
    </section>
  </div>
</body>
</html>`;
}

function parseTiffInfo(tiffPath) {
  const info = execFileSync('/usr/bin/tiffutil', ['-info', tiffPath], { encoding: 'utf8' });
  const dimensions = [...info.matchAll(/Image Width: (\d+) Image Length: (\d+)/g)].map((m) => [
    Number(m[1]),
    Number(m[2]),
  ]);
  const resolutions = [...info.matchAll(/Resolution: ([\d.]+), ([\d.]+)/g)].map((m) => [
    Number(m[1]),
    Number(m[2]),
  ]);
  return { info, dimensions, resolutions };
}

function buildRetinaTiff(png1xPath, png2xPath, outTiffPath, width, height) {
  // tiffutil -cathidpicheck keys off the @2x suffix to emit exact 72 / 144 DPI LZW directories.
  execFileSync('/usr/bin/tiffutil', ['-cathidpicheck', png1xPath, png2xPath, '-out', outTiffPath]);

  const parsed = parseTiffInfo(outTiffPath);
  const expectedDims = [
    [width, height],
    [width * 2, height * 2],
  ];
  const expectedRes = [
    [72, 72],
    [144, 144],
  ];
  if (
    JSON.stringify(parsed.dimensions) !== JSON.stringify(expectedDims) ||
    JSON.stringify(parsed.resolutions) !== JSON.stringify(expectedRes)
  ) {
    throw new Error(
      `Generated TIFF metadata mismatch: dims=${JSON.stringify(parsed.dimensions)}, res=${JSON.stringify(parsed.resolutions)}`,
    );
  }
}

export async function renderDmgBackground({
  pngOut = OUTPUT_PNG_PATH,
  tiffOut = OUTPUT_TIFF_PATH,
  previewGuidesOut = null,
} = {}) {
  const metrics = loadDmgMetrics();
  const workDir = mkdtempSync(join(tmpdir(), 'speak-more-dmg-bg-'));
  const browser = await chromium.launch({ headless: true });

  try {
    const png1xPath = join(workDir, 'background.png');
    const png2xPath = join(workDir, 'background@2x.png');

    const renderScale = async (scale, targetPath, showGuides = false) => {
      const context = await browser.newContext({
        viewport: { width: metrics.width, height: metrics.height },
        deviceScaleFactor: scale,
      });
      try {
        const page = await context.newPage();
        await page.setContent(buildDmgBackgroundHtml(metrics, { showGuides }), {
          waitUntil: 'load',
        });
        await page.screenshot({ path: targetPath, type: 'png' });
      } finally {
        await context.close();
      }
    };

    await renderScale(1, png1xPath, false);
    await renderScale(2, png2xPath, false);
    if (previewGuidesOut) {
      await renderScale(2, resolve(previewGuidesOut), true);
    }

    copyFileSync(png2xPath, pngOut);
    buildRetinaTiff(png1xPath, png2xPath, tiffOut, metrics.width, metrics.height);
    return { pngOut, tiffOut, metrics };
  } finally {
    await browser.close();
    rmSync(workDir, { recursive: true, force: true });
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const guideIdx = process.argv.indexOf('--preview-guides');
  const previewGuidesOut = guideIdx >= 0 ? process.argv[guideIdx + 1] : null;
  if (guideIdx >= 0 && !previewGuidesOut) {
    throw new Error('Expected output path after --preview-guides');
  }
  const result = await renderDmgBackground({ previewGuidesOut });
  console.log(
    JSON.stringify({
      pngOut: result.pngOut,
      tiffOut: result.tiffOut,
      window: `${result.metrics.width}x${result.metrics.height}`,
      appPosition: result.metrics.appPosition,
      applicationFolderPosition: result.metrics.applicationFolderPosition,
    }),
  );
}
