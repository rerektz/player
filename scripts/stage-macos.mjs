import { copyFileSync, mkdirSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';

// Both Tauri targets produce RMusic.app.tar.gz. Keep the exact signed bytes
// and rename each archive together with its detached signature before upload.
const target = process.argv[2];
const label = new Map([
  ['aarch64-apple-darwin', 'macos-arm64'],
  ['x86_64-apple-darwin', 'macos-x64'],
]).get(target);
if (!label) throw new Error('Expected a macOS Rust target');

function bundleFile(kind, suffix) {
  const dir = join('target', target, 'release', 'bundle', kind);
  const files = readdirSync(dir).filter(name => name.endsWith(suffix));
  if (files.length !== 1) throw new Error('Expected exactly one ' + suffix + ' in ' + dir);
  return join(dir, files[0]);
}

const archive = bundleFile('macos', '.app.tar.gz');
const dmg = bundleFile('dmg', '.dmg');
const dir = join('staged', label);
mkdirSync(dir, { recursive: true });
for (const [path, suffix] of [[archive, '.app.tar.gz'], [archive + '.sig', '.app.tar.gz.sig'], [dmg, '.dmg']]) {
  const file = statSync(path);
  if (!file.isFile() || !file.size) throw new Error('Missing or empty bundle file ' + path);
  copyFileSync(path, join(dir, 'RMusic-' + label + suffix));
}
