/** Export TypeScript bindings from Rust into a staging directory, then sync changed files. */
import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import { isMain, run, workspaceRoot } from './rust-env.mjs';

function collectTsFiles(rootDir) {
  const results = [];
  if (!fs.existsSync(rootDir)) return results;

  function walk(currentDir) {
    for (const entry of fs.readdirSync(currentDir, { withFileTypes: true })) {
      const fullPath = path.join(currentDir, entry.name);
      if (entry.isDirectory()) {
        walk(fullPath);
      } else if (entry.isFile() && entry.name.endsWith('.ts')) {
        results.push(fullPath);
      }
    }
  }

  walk(rootDir);
  return results;
}

export function generateTsBindings() {
  const generatedDirectory = path.join(workspaceRoot, 'apps', 'web', 'src', 'shared', 'desktop', 'generated');
  const stagingDirectory = path.join(workspaceRoot, 'target', `ts-rs-binding-stage-${process.pid}`);

  fs.mkdirSync(stagingDirectory, { recursive: true });
  try {
    // `.cargo/config.toml` sends ordinary test exports to the ignored root
    // target directory. Canonical generation uses an isolated staging tree so
    // Rust never truncates a checked-in .ts file currently mapped by Vite, tsc,
    // an editor, or antivirus. Only changed files are copied after every export
    // test has succeeded.
    //
    // Binding exports compile the Desktop DTOs but do not bundle an app. Skip
    // packaged binaries and resources so generation neither needs the release
    // Demo Worker artifact nor overwrites FFmpeg DLLs used by the running app.
    run('cargo', ['test', '--quiet', '--workspace', 'export_bindings_', '--', '--test-threads=1'], {
      env: {
        ...process.env,
        TS_RS_EXPORT_DIR: stagingDirectory,
        TAURI_CONFIG: '{"bundle":{"externalBin":[],"resources":[]}}',
      },
    });

    const expected = new Set();
    const normalizeKey = (relative) => (process.platform === 'win32' ? relative.toLowerCase() : relative);

    for (const source of collectTsFiles(stagingDirectory)) {
      const relative = path.relative(stagingDirectory, source);
      expected.add(normalizeKey(relative));
      const destination = path.join(generatedDirectory, relative);
      fs.mkdirSync(path.dirname(destination), { recursive: true });

      let changed = !fs.existsSync(destination);
      if (!changed) {
        const sourceText = fs.readFileSync(source, 'utf8');
        const destinationText = fs.readFileSync(destination, 'utf8');
        changed = sourceText !== destinationText;
      }
      if (changed) {
        fs.copyFileSync(source, destination);
      }
    }

    for (const existing of collectTsFiles(generatedDirectory)) {
      const relative = path.relative(generatedDirectory, existing);
      if (!expected.has(normalizeKey(relative))) {
        fs.rmSync(existing, { force: true });
      }
    }
  } finally {
    if (fs.existsSync(stagingDirectory)) {
      fs.rmSync(stagingDirectory, { recursive: true, force: true });
    }
  }
}

if (isMain(import.meta.url)) {
  generateTsBindings();
}
