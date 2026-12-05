/** Verify or regenerate vendor/demoparser/MANIFEST.sha256 over the vendored source tree. */
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const args = process.argv.slice(2);
const update = args.includes('--update');
const unknownArgs = args.filter((arg) => arg !== '--update');
if (unknownArgs.length > 0) {
  throw new Error(`Unknown argument(s): ${unknownArgs.join(', ')}. Usage: node verify-manifest.mjs [--update]`);
}

const vendorRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)));
const vendorPrefix =
  (process.platform === 'win32' ? vendorRoot.toLowerCase() : vendorRoot) + path.sep;
const manifestPath = path.join(vendorRoot, 'MANIFEST.sha256');

function getRelativeVendorPath(fullPath) {
  const absolutePath = path.resolve(fullPath);
  const comparable = process.platform === 'win32' ? absolutePath.toLowerCase() : absolutePath;
  if (!comparable.startsWith(vendorPrefix)) {
    throw new Error(`Path escaped vendored root: ${absolutePath}`);
  }
  return absolutePath.slice(vendorRoot.length + 1).replaceAll('\\', '/');
}

function isIgnoredVendorPath(relativePath) {
  if (relativePath === 'MANIFEST.sha256') return true;
  const segments = relativePath.split('/');
  if (segments[segments.length - 1] === 'Cargo.lock') return true;
  return segments.includes('target');
}

function sha256File(filePath) {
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

const records = [];

function walk(directory) {
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const fullPath = path.join(directory, entry.name);
    const relativePath = getRelativeVendorPath(fullPath);
    if (isIgnoredVendorPath(relativePath)) {
      continue;
    }

    const stat = fs.lstatSync(fullPath);
    if (entry.isSymbolicLink() || stat.isSymbolicLink()) {
      throw new Error(`Vendored tree must not contain links or reparse points: ${relativePath}`);
    }
    if (stat.isDirectory()) {
      walk(fullPath);
      continue;
    }
    if (!stat.isFile()) {
      throw new Error(`Vendored tree contains unsupported entry type: ${relativePath}`);
    }

    const digest = sha256File(fullPath);
    records.push(`${digest}  ${relativePath}`);
  }
}

walk(vendorRoot);

records.sort((left, right) => (left < right ? -1 : left > right ? 1 : 0));
const recordBody = `${records.join('\n')}\n`;
const treeDigest = crypto.createHash('sha256').update(Buffer.from(recordBody, 'utf8')).digest('hex');
const expectedManifest = `${recordBody}${treeDigest}  TREE_SHA256\n`;

if (update) {
  fs.writeFileSync(manifestPath, expectedManifest, 'utf8');
  console.log(`Updated ${manifestPath} (${records.length} files, tree ${treeDigest})`);
  process.exit(0);
}

if (!fs.existsSync(manifestPath) || !fs.statSync(manifestPath).isFile()) {
  throw new Error(`Missing vendored manifest: ${manifestPath}`);
}

const actualManifest = fs
  .readFileSync(manifestPath, 'utf8')
  .replaceAll('\r\n', '\n')
  .replaceAll('\r', '\n');
if (actualManifest !== expectedManifest) {
  throw new Error(
    'Vendored manifest mismatch. Run node vendor/demoparser/verify-manifest.mjs --update only after reviewing intentional source changes.',
  );
}

console.log(`Verified ${records.length} files; tree SHA-256 ${treeDigest}`);
