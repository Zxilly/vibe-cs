/** Download, verify, and install the pinned FFmpeg LGPL shared SDK under .deps/ffmpeg. */
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import { isMain, run, sha256File, workspaceRoot } from './rust-env.mjs';

const dependencyRoot = path.join(workspaceRoot, '.deps');
const destination = path.join(dependencyRoot, 'ffmpeg');
const sdkVersion = 'ffmpeg-n8.1.3-9-g29e619e767-win64-lgpl-shared-8.1';
const archiveName = `${sdkVersion}.zip`;
const archivePath = path.join(dependencyRoot, archiveName);
// BtbN retains monthly builds for two years; daily build tags expire after 14 days.
const releaseBaseUrl = 'https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-09-30-13-08';
const downloadUrl = `${releaseBaseUrl}/${archiveName}`;
const checksumUrl = `${releaseBaseUrl}/checksums.sha256`;
const checksumFile = path.join(dependencyRoot, 'ffmpeg-checksums.sha256');
const markerName = '.vibe-cs-sdk-version';
const cliExecutables = ['ffmpeg.exe', 'ffplay.exe', 'ffprobe.exe'];

function removeFfmpegCliExecutables(sdkRoot) {
  for (const name of cliExecutables) {
    const filePath = path.join(sdkRoot, 'bin', name);
    if (fs.existsSync(filePath) && fs.statSync(filePath).isFile()) {
      fs.rmSync(filePath, { force: true });
    }
  }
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

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/gu, '\\$&');
}

export function bootstrapFfmpegSdk() {
  const markerPath = path.join(destination, markerName);
  const libPath = path.join(destination, 'lib', 'avcodec.lib');
  if (
    fs.existsSync(libPath) &&
    fs.existsSync(markerPath) &&
    fs.readFileSync(markerPath, 'utf8').trim() === sdkVersion
  ) {
    removeFfmpegCliExecutables(destination);
    return;
  }

  fs.mkdirSync(dependencyRoot, { recursive: true });
  const checksumPartial = `${checksumFile}.partial`;
  fs.rmSync(checksumPartial, { force: true });
  downloadFile(checksumUrl, checksumPartial);
  fs.renameSync(checksumPartial, checksumFile);

  const checksumPattern = new RegExp(`^([0-9a-fA-F]{64})\\s+\\*?${escapeRegExp(archiveName)}$`, 'u');
  const checksumLine = fs
    .readFileSync(checksumFile, 'utf8')
    .split(/\r?\n/u)
    .find((line) => checksumPattern.test(line));
  if (!checksumLine) {
    throw new Error(`The FFmpeg release checksum manifest does not contain ${archiveName}`);
  }
  const expectedSha256 = checksumPattern.exec(checksumLine)[1].toLowerCase();

  if (fs.existsSync(archivePath) && sha256File(archivePath) !== expectedSha256) {
    fs.rmSync(archivePath, { force: true });
  }
  if (!fs.existsSync(archivePath)) {
    const partial = `${archivePath}.partial`;
    fs.rmSync(partial, { force: true });
    downloadFile(downloadUrl, partial);
    fs.renameSync(partial, archivePath);
  }

  const actualSha256 = sha256File(archivePath);
  if (actualSha256 !== expectedSha256) {
    throw new Error(`FFmpeg SDK checksum mismatch: expected ${expectedSha256}, received ${actualSha256}`);
  }

  const staging = path.join(dependencyRoot, `.ffmpeg-staging-${crypto.randomUUID()}`);
  fs.mkdirSync(staging, { recursive: true });
  let previous = null;
  try {
    const tar = process.platform === 'win32' ? 'tar.exe' : 'tar';
    run(tar, ['-xf', archivePath, '-C', staging]);

    const sourceEntry = fs.readdirSync(staging, { withFileTypes: true }).find((entry) => entry.isDirectory());
    const sourceDir = sourceEntry ? path.join(staging, sourceEntry.name) : null;
    if (!sourceDir || !fs.existsSync(path.join(sourceDir, 'lib', 'avcodec.lib'))) {
      throw new Error('Downloaded FFmpeg SDK does not contain the expected import libraries.');
    }

    removeFfmpegCliExecutables(sourceDir);
    fs.writeFileSync(path.join(sourceDir, markerName), sdkVersion, 'utf8');

    if (fs.existsSync(destination)) {
      previous = path.join(dependencyRoot, `.ffmpeg-previous-${crypto.randomUUID()}`);
      fs.renameSync(destination, previous);
    }

    try {
      fs.renameSync(sourceDir, destination);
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
}

if (isMain(import.meta.url)) {
  bootstrapFfmpegSdk();
}
