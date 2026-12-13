import { cp, mkdir, rm, stat } from 'node:fs/promises';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const EDGEONE_CLI = 'edgeone@1.7.8';
const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const appRoot = path.resolve(scriptDir, '..');
const distDir = path.join(appRoot, 'dist');
const routesPath = path.join(appRoot, 'deployment', 'edgeone', 'routes.json');
const edgeoneOutputDir = path.join(appRoot, '.edgeone');

function runCommand(command, args, opts = {}) {
  const result = spawnSync(command, args, {
    stdio: 'inherit',
    shell: process.platform === 'win32',
    ...opts,
  });
  if (result.error) {
    throw result.error;
  }
  if (result.status !== 0) {
    throw new Error(`Command failed (${result.status}): ${command} ${args.join(' ')}`);
  }
}

async function prepareEdgeoneBundle() {
  const indexHtml = path.join(distDir, 'index.html');
  try {
    await stat(indexHtml);
  } catch {
    throw new Error(`Missing built site at ${indexHtml}. Run "pnpm build" first.`);
  }

  await rm(edgeoneOutputDir, { recursive: true, force: true });
  await mkdir(path.join(edgeoneOutputDir, 'assets'), { recursive: true });
  // Map assets (1.4 GB across 7 full-resolution CS2 maps) are hosted on Cloudflare R2
  // (cs-watch-assets.zxilly.com) so EdgeOne Makers stays well under its deployment size cap.
  await cp(distDir, path.join(edgeoneOutputDir, 'assets'), {
    recursive: true,
    filter: (src) => path.resolve(src) !== path.join(distDir, 'maps'),
  });
  await cp(routesPath, path.join(edgeoneOutputDir, 'routes.json'));
}

async function main() {
  const args = new Set(process.argv.slice(2));
  const prepareOnly = args.has('--prepare-only') || args.has('--dry-run');

  await prepareEdgeoneBundle();
  console.log(`[edgeone] Prepared prebuilt bundle at ${edgeoneOutputDir}`);

  if (prepareOnly) {
    return;
  }

  const token = process.env.EDGEONE_API_TOKEN?.trim();
  const projectName = process.env.EDGEONE_PROJECT_NAME?.trim() || 'cs-watch';

  if (!token) {
    throw new Error('EDGEONE_API_TOKEN environment variable is required for EdgeOne deployment.');
  }

  runCommand('npx', ['--yes', EDGEONE_CLI, 'login', '--site', 'china', '--token', token], {
    cwd: appRoot,
  });

  runCommand(
    'npx',
    [
      '--yes',
      EDGEONE_CLI,
      'makers',
      'deploy',
      edgeoneOutputDir,
      '--name',
      projectName,
      '--env',
      'production',
      '--skip-ai-gateway-sync',
    ],
    { cwd: appRoot },
  );

  console.log(`[edgeone] Deployed ${projectName} (cs-watch.zxilly.com) to production.`);
}

await main();
