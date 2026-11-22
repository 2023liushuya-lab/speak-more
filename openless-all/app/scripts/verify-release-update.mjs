// Exercise the native updater against staged release assets on loopback, before public upload.
import { createServer } from 'node:http';
import { createReadStream, readFileSync, statSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
const dir = resolve(process.argv[2]);
const manifest = JSON.parse(readFileSync(join(dir, 'latest.json'), 'utf8'));
const asset = 'SpeakMore-macOS-arm64.app.tar.gz';
const server = createServer((req, res) => {
  if (req.url === '/latest.json') {
    res.setHeader('content-type', 'application/json');
    res.end(JSON.stringify(manifest));
  } else if (req.url === '/' + asset) {
    res.setHeader('content-length', statSync(join(dir, asset)).size);
    createReadStream(join(dir, asset)).pipe(res);
  } else {
    res.writeHead(404).end();
  }
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const base = 'http://127.0.0.1:' + server.address().port;
manifest.platforms['darwin-aarch64'].url = base + '/' + asset;
try {
  const child = spawn(
    'cargo',
    [
      'run',
      '--quiet',
      '--release',
      '--locked',
      '--features',
      'custom-protocol',
      '--example',
      'signed_update_smoke',
      '--',
      base + '/latest.json',
      process.argv[3] || '0.1.0-beta.3',
      manifest.version,
    ],
    { cwd: new URL('../src-tauri/', import.meta.url), stdio: 'inherit' },
  );
  const [code] = await once(child, 'exit');
  if (code !== 0) process.exitCode = 1;
} finally {
  server.close();
}
