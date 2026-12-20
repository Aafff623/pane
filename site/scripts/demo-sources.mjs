import { createHash } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import { relative, resolve } from 'node:path';

export function demoSourceHashes(source, site) {
  const src = resolve(source, 'src');
  const appFiles = ['index.html', 'package.json', 'pnpm-lock.yaml'];
  for (const entry of readdirSync(src, { withFileTypes: true, recursive: true })) {
    if (entry.isFile()) {
      appFiles.push(relative(source, resolve(entry.parentPath, entry.name)).replaceAll('\\', '/'));
    }
  }
  const siteFiles = ['demo/bridge.ts', 'scripts/build-demo.mjs', 'scripts/demo-sources.mjs'];
  const entries = [
    ...appFiles.sort().map((file) => [file, resolve(source, file)]),
    ...siteFiles.map((file) => [`site/${file}`, resolve(site, file)]),
  ];
  return Object.fromEntries(entries.map(([file, absolute]) => {
    const raw = readFileSync(absolute);
    const isText = /\.(css|html|json|md|mjs|svg|tsx?|txt|yaml)$/.test(file) || /\/LICENSE(?:\.[^/]+)?$/.test(file);
    const content = isText
      ? raw.toString('utf8').replaceAll('\r\n', '\n')
      : raw;
    return [file, createHash('sha256').update(content).digest('hex')];
  }));
}
