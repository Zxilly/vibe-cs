/** Download, verify, and extract the pinned managed HLAE release under .deps/hlae/<version>. */
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import { isMain, run, sha256File, workspaceRoot } from './rust-env.mjs';

const managedRustSource = path.join(workspaceRoot, 'crates', 'hlae', 'src', 'managed.rs');
const hlaeRoot = path.join(workspaceRoot, '.deps', 'hlae');

function readRustStringConst(source, name) {
  const match = new RegExp(`pub\\s+const\\s+${name}\\s*:\\s*&str\\s*=\\s*"([^"]+)"\\s*;`, 'u').exec(source);
  if (!match) {
    throw new Error(`Unable to parse string constant ${name} from ${managedRustSource}`);
  }
  return match[1];
}

function readRustLocalStringConst(source, name) {
  const match = new RegExp(`const\\s+${name}\\s*:\\s*&str\\s*=\\s*"([^"]+)"\\s*;`, 'u').exec(source);
  if (!match) {
    throw new Error(`Unable to parse string constant ${name} from ${managedRustSource}`);
  }
  return match[1];
}

function readRustU64Const(source, name) {
  const match = new RegExp(`pub\\s+const\\s+${name}\\s*:\\s*u64\\s*=\\s*([0-9_]+)\\s*;`, 'u').exec(source);
  if (!match) {
    throw new Error(`Unable to parse u64 constant ${name} from ${managedRustSource}`);
  }
  const value = Number(match[1].replaceAll('_', ''));
  if (!Number.isSafeInteger(value) || value <= 0) {
    throw new Error(`Invalid u64 constant ${name} in ${managedRustSource}: ${match[1]}`);
  }
  return value;
}

export function readPinnedHlaeRelease() {
  const source = fs.readFileSync(managedRustSource, 'utf8');
  const version = readRustStringConst(source, 'HLAE_MANAGED_RELEASE_VERSION');
  const archiveUrl = readRustStringConst(source, 'HLAE_MANAGED_ARCHIVE_URL');
  const archiveSize = readRustU64Const(source, 'HLAE_MANAGED_ARCHIVE_SIZE');
  const archiveSha256 = readRustStringConst(source, 'HLAE_MANAGED_ARCHIVE_SHA256').toLowerCase();
  const cachedArchiveFile = readRustLocalStringConst(source, 'MANAGED_ARCHIVE_FILE');
  const archiveName = path.posix.basename(new URL(archiveUrl).pathname);
  return {
    version,
    archiveUrl,
    archiveSize,
    archiveSha256,
    cachedArchiveFile,
    archiveName,
  };
}

function downloadFile(uri, outputPath) {
  const curl = process.platform === 'win32' ? 'curl.exe' : 'curl';
  run(curl, [
    '--fail',
    '--location',
    '--silent',
    '--show-error',
    '--retry',
    '3',
    '--connect-timeout',
    '20',
    '--output',
    outputPath,
    uri,
  ]);
}

function matchesExpectedArchive(filePath, expectedSize, expectedSha256) {
  if (!fs.existsSync(filePath)) return false;
  const stat = fs.statSync(filePath);
  if (!stat.isFile() || stat.size !== expectedSize) return false;
  return sha256File(filePath) === expectedSha256;
}

function cleanupStaleEntries(root, keepName) {
  if (!fs.existsSync(root)) return;
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    if (entry.name === keepName) continue;
    fs.rmSync(path.join(root, entry.name), { recursive: true, force: true });
  }
}

export function bootstrapHlae() {
  const release = readPinnedHlaeRelease();
  const destination = path.join(hlaeRoot, release.version);
  const cachedArchive = path.join(destination, release.cachedArchiveFile);
  const executablePath = path.join(destination, 'HLAE.exe');
  const source2HookPath = path.join(destination, 'x64', 'AfxHookSource2.dll');

  if (
    fs.existsSync(executablePath) &&
    fs.existsSync(source2HookPath) &&
    matchesExpectedArchive(cachedArchive, release.archiveSize, release.archiveSha256)
  ) {
    cleanupStaleEntries(hlaeRoot, release.version);
    return destination;
  }

  fs.mkdirSync(hlaeRoot, { recursive: true });
  const archivePath = path.join(hlaeRoot, release.archiveName);
  if (!matchesExpectedArchive(archivePath, release.archiveSize, release.archiveSha256)) {
    fs.rmSync(archivePath, { force: true });
    const partial = `${archivePath}.partial`;
    fs.rmSync(partial, { force: true });
    downloadFile(release.archiveUrl, partial);
    const partialStat = fs.statSync(partial);
    if (partialStat.size !== release.archiveSize) {
      fs.rmSync(partial, { force: true });
      throw new Error(
        `HLAE archive size mismatch: expected ${release.archiveSize}, received ${partialStat.size}`,
      );
    }
    const actualSha256 = sha256File(partial);
    if (actualSha256 !== release.archiveSha256) {
      fs.rmSync(partial, { force: true });
      throw new Error(
        `HLAE archive checksum mismatch: expected ${release.archiveSha256}, received ${actualSha256}`,
      );
    }
    fs.renameSync(partial, archivePath);
  }

  const staging = path.join(hlaeRoot, `.hlae-staging-${crypto.randomUUID()}`);
  fs.mkdirSync(staging, { recursive: true });
  let previous = null;
  try {
    const tar = process.platform === 'win32' ? 'tar.exe' : 'tar';
    run(tar, ['-xf', archivePath, '-C', staging]);

    if (
      !fs.existsSync(path.join(staging, 'HLAE.exe')) ||
      !fs.existsSync(path.join(staging, 'x64', 'AfxHookSource2.dll'))
    ) {
      throw new Error('Extracted HLAE archive does not contain HLAE.exe and x64/AfxHookSource2.dll.');
    }

    fs.copyFileSync(archivePath, path.join(staging, release.cachedArchiveFile));

    if (fs.existsSync(destination)) {
      previous = path.join(hlaeRoot, `.hlae-previous-${crypto.randomUUID()}`);
      fs.renameSync(destination, previous);
    }

    try {
      fs.renameSync(staging, destination);
    } catch (error) {
      if (previous && fs.existsSync(previous) && !fs.existsSync(destination)) {
        fs.renameSync(previous, destination);
      }
      throw error;
    }

    if (previous && fs.existsSync(previous)) {
      fs.rmSync(previous, { recursive: true, force: true });
    }
  } finally {
    if (fs.existsSync(staging)) {
      fs.rmSync(staging, { recursive: true, force: true });
    }
  }

  fs.rmSync(archivePath, { force: true });
  cleanupStaleEntries(hlaeRoot, release.version);
  return destination;
}

if (isMain(import.meta.url)) {
  bootstrapHlae();
}
