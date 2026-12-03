#!/usr/bin/env node
// Refuse to pack an npm tarball without the staged launcher and skill sources.
// The publishable tarball is produced by scripts/package.py, which stages these
// files into npm-src before running `npm pack --ignore-scripts`.
'use strict';
const fs = require('node:fs');
const path = require('node:path');

const root = path.resolve(__dirname, '..');
const required = [
  'dme_package/launcher.py',
  'dme_package/skill/SKILL.md',
  'dme_package/skill/Cargo.toml',
  'dme_package/skill/src/main.rs',
  'dme_package/skill/scripts/build.sh',
  'dme_package/skill/scripts/agent.py',
];
const missing = required.filter((name) => !fs.existsSync(path.join(root, name)));
if (missing.length > 0) {
  console.error(JSON.stringify({
    status: 'error',
    error: 'npm package is not staged; missing: ' + missing.join(', '),
    fix: 'run python3 scripts/package.py --output <dir> and publish the npm tarball from <dir>/dist',
  }));
  process.exit(1);
}
