import { existsSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import assert from 'node:assert/strict';

for (const file of ['README.md', 'README_EN.md', 'assets/README.en.md', 'assets/SCREENSHOTS.md', 'assets/SCREENSHOTS.en.md']) {
  test(file, () => {
    const source = new URL('../' + file, import.meta.url);
    const links = readFileSync(source, 'utf8').matchAll(/(?:\]\(|(?:href|src)=")([^")\s]+)/g);
    const missing = [];
    for (const [, link] of links) {
      const target = new URL(link, source);
      if (target.protocol === 'file:' && !existsSync(target)) missing.push(link);
    }
    assert.deepEqual(missing, [], 'Resolve local links relative to ' + file);
  });
}
