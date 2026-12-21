import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { COLOR_PALETTES, normalizeColorPalette } from '../src/appearancePreferences.ts';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');

test('every built-in palette has light and dark styling and is accepted by the config', () => {
  const css = read('../src/colorPalettes.css');
  const config = read('../src-tauri/src/config.rs');
  assert.equal(COLOR_PALETTES.length, 6);
  assert.equal(normalizeColorPalette('retired-skin'), 'default');
  for (const [id] of COLOR_PALETTES.slice(1)) {
    assert.equal(normalizeColorPalette(id), id);
    assert.ok(css.includes(`[data-color-palette="${id}"]`), `${id} light`);
    assert.ok(css.includes(`[data-color-palette="${id}"][data-theme="dark"]`), `${id} dark`);
    assert.ok(config.includes(`"${id}"`), `${id} config`);
  }
});

test('archived skins have no entry point or public listing', () => {
  const html = read('../index.html');
  const settings = read('../src/main.ts');
  const native = read('../src-tauri/src/lib.rs');
  assert.doesNotMatch(html, /id="skin-btn"|href="\/src\/skins\.css"/);
  assert.doesNotMatch(settings, /st-skins|skin-pack-download|skin_pack_list/);
  assert.doesNotMatch(native, /skin_pack_download,|skin_pack_install,/);
  assert.deepEqual(JSON.parse(read('../site/public/skins/index.json')).packs, []);
  assert.equal(JSON.parse(read('../skins/archive/index.json')).packs.length, 3);
});

test('sharing captures the selected palette and still waits for fonts', () => {
  const source = read('../src/main.ts');
  const snapshot = read('../src/shareSnapshot.ts');
  assert.match(snapshot, /await document\.fonts\.ready/);
  assert.match(source, /colorPalette: normalizeColorPalette\(config\.colorPalette\)/);
  assert.match(snapshot, /data-color-palette="\$\{opts\.colorPalette \?\? ""\}"/);
});
