/** Run the full local Rust and Web quality gate suite. */
import { checkRustFormat } from './check-rust-format.mjs';
import { checkTsBindingConfig } from './check-ts-binding-config.mjs';
import { isMain, run, runPnpm } from './rust-env.mjs';

export function runAllChecks() {
  checkRustFormat();
  checkTsBindingConfig();
  run('cargo', ['clippy', '--workspace', '--all-targets', '--', '-D', 'warnings']);
  run('cargo', ['test', '--workspace']);
  runPnpm(['install', '--frozen-lockfile']);
  runPnpm(['typecheck']);
  runPnpm(['test']);
  runPnpm(['build']);
}

if (isMain(import.meta.url)) {
  runAllChecks();
}
