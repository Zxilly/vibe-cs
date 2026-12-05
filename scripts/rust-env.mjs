/** Shared helpers for workspace build, check, and desktop launcher scripts. */
import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

export const workspaceRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

export function isMain(metaUrl) {
  if (process.argv[1] === undefined) return false;
  const entry = path.resolve(process.argv[1]);
  const current = path.resolve(fileURLToPath(metaUrl));
  return process.platform === 'win32'
    ? entry.toLowerCase() === current.toLowerCase()
    : entry === current;
}

export function envWithCargo(baseEnv = process.env) {
  const env = { ...baseEnv };
  const cargoBin = env.CARGO_HOME
    ? path.join(env.CARGO_HOME, 'bin')
    : path.join(os.homedir(), '.cargo', 'bin');
  if (!fs.existsSync(cargoBin)) return env;

  const pathKey = Object.keys(env).find((key) => key.toLowerCase() === 'path') ?? 'PATH';
  const currentPath = env[pathKey] ?? '';
  const entries = currentPath.split(path.delimiter).filter(Boolean);
  const target = process.platform === 'win32' ? cargoBin.toLowerCase() : cargoBin;
  const alreadyPresent = entries.some((entry) => {
    const normalized = path.resolve(entry);
    return (process.platform === 'win32' ? normalized.toLowerCase() : normalized) === target;
  });
  if (!alreadyPresent) {
    env[pathKey] = currentPath ? `${currentPath}${path.delimiter}${cargoBin}` : cargoBin;
  }
  return env;
}

export function run(command, args, options = {}) {
  const { allowFailure = false, cwd = workspaceRoot, env, stdio = 'inherit', encoding } = options;
  const result = spawnSync(command, args, {
    cwd,
    env: envWithCargo(env),
    stdio,
    encoding,
    shell: false,
  });
  if (result.error) {
    throw new Error(`Failed to execute ${command}: ${result.error.message}`);
  }
  if (!allowFailure && result.status !== 0) {
    throw new Error(`${command} ${args.join(' ')} exited with code ${result.status ?? 'unknown'}.`);
  }
  return result;
}

function resolvePnpmCommand() {
  const npmExecPath = process.env.npm_execpath;
  if (npmExecPath && fs.existsSync(npmExecPath)) {
    if (/\.[cm]?js$/iu.test(npmExecPath)) {
      return { command: process.execPath, prefix: [npmExecPath] };
    }
    return { command: npmExecPath, prefix: [] };
  }

  if (process.platform === 'win32') {
    const located = spawnSync('where.exe', ['pnpm.exe'], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
      shell: false,
    });
    const exe = located.stdout?.split(/\r?\n/u).map((line) => line.trim()).find(Boolean);
    if (located.status === 0 && exe) {
      return { command: exe, prefix: [] };
    }
    const corepackPnpm = path.join(path.dirname(process.execPath), 'node_modules', 'corepack', 'dist', 'pnpm.js');
    if (fs.existsSync(corepackPnpm)) {
      return { command: process.execPath, prefix: [corepackPnpm] };
    }
  }

  return { command: 'pnpm', prefix: [] };
}

export function runPnpm(args, options = {}) {
  const { command, prefix } = resolvePnpmCommand();
  return run(command, [...prefix, ...args], options);
}

export function copyFileAtomically(source, destination) {
  const directory = path.dirname(destination);
  fs.mkdirSync(directory, { recursive: true });
  const temporary = path.join(directory, `.${path.basename(destination)}.${crypto.randomUUID()}.tmp`);
  try {
    fs.copyFileSync(source, temporary);
    fs.renameSync(temporary, destination);
  } finally {
    if (fs.existsSync(temporary)) {
      fs.rmSync(temporary, { force: true });
    }
  }
}

export function writeFileAtomically(destination, content, encoding = 'utf8') {
  const directory = path.dirname(destination);
  fs.mkdirSync(directory, { recursive: true });
  const temporary = path.join(directory, `.${path.basename(destination)}.${crypto.randomUUID()}.tmp`);
  try {
    fs.writeFileSync(temporary, content, encoding);
    fs.renameSync(temporary, destination);
  } finally {
    if (fs.existsSync(temporary)) {
      fs.rmSync(temporary, { force: true });
    }
  }
}

export function sha256File(filePath) {
  const hash = crypto.createHash('sha256');
  const fd = fs.openSync(filePath, 'r');
  try {
    const buffer = Buffer.allocUnsafe(1024 * 1024);
    let bytesRead;
    while ((bytesRead = fs.readSync(fd, buffer, 0, buffer.length, null)) > 0) {
      hash.update(buffer.subarray(0, bytesRead));
    }
  } finally {
    fs.closeSync(fd);
  }
  return hash.digest('hex');
}
