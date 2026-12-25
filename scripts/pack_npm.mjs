#!/usr/bin/env node
'use strict';

// Stages @bizbox/box-adb and its platform packages into dist/npm/ from the
// release archives in dist/.
//
// Usage:
//   node scripts/pack_npm.mjs [--version 0.2.2] [--dist dist] [--out dist/npm]

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const TARGETS = [
  { platform: 'darwin-x64',   npmOs: 'darwin', npmCpu: 'x64',   archive: 'macos',   lipoArch: 'x86_64', exe: '',     mirrorExe: '' },
  { platform: 'darwin-arm64', npmOs: 'darwin', npmCpu: 'arm64', archive: 'macos',   lipoArch: 'arm64',  exe: '',     mirrorExe: '' },
  { platform: 'linux-x64',    npmOs: 'linux',  npmCpu: 'x64',   archive: 'linux',   exe: '',     mirrorExe: '' },
  { platform: 'win32-x64',    npmOs: 'win32',  npmCpu: 'x64',   archive: 'windows', exe: '.exe', mirrorExe: '.exe' },
];

const args = process.argv.slice(2);
function getFlag(name, def) {
  const idx = args.indexOf(name);
  return idx >= 0 && idx + 1 < args.length ? args[idx + 1] : def;
}

const rootPkgPath = path.resolve('npm/box-adb/package.json');
const rootPkg = JSON.parse(fs.readFileSync(rootPkgPath, 'utf8'));
const version = getFlag('--version', rootPkg.version).replace(/^v/, '');
const distDir = path.resolve(getFlag('--dist', 'dist'));
const outDir = path.resolve(getFlag('--out', 'dist/npm'));

const archives = {
  macos: path.join(distDir, `box-adb-${version}-macos-universal.tar.gz`),
  linux: path.join(distDir, `box-adb-${version}-linux-x86_64.tar.gz`),
  windows: path.join(distDir, `box-adb-${version}-windows-x86_64.zip`),
};
for (const [name, archive] of Object.entries(archives)) {
  if (!fs.existsSync(archive)) {
    throw new Error(`Missing release archive: ${archive} (run scripts/build-box-adb-release.sh first)`);
  }
}

const work = fs.mkdtempSync(path.join(os.tmpdir(), 'box-adb-npm-'));
try {
  const extracted = {
    macos: path.join(work, 'macos'),
    linux: path.join(work, 'linux'),
    windows: path.join(work, 'windows'),
  };
  for (const dir of Object.values(extracted)) {
    fs.mkdirSync(dir, { recursive: true });
  }
  execFileSync('tar', ['-xzf', archives.macos, '-C', extracted.macos]);
  execFileSync('tar', ['-xzf', archives.linux, '-C', extracted.linux]);
  execFileSync('unzip', ['-q', archives.windows, '-d', extracted.windows]);

  const macosDir = path.join(extracted.macos, `box-adb-${version}-macos-universal`);
  const linuxDir = path.join(extracted.linux, `box-adb-${version}-linux-x86_64`);
  const windowsDir = path.join(extracted.windows, `box-adb-${version}-windows-x86_64`);

  fs.rmSync(outDir, { recursive: true, force: true });
  fs.mkdirSync(outDir, { recursive: true });

  const optionalDeps = {};

  for (const t of TARGETS) {
    const pkgName = `@bizbox/box-adb-${t.platform}`;
    const pkgDir = path.join(outDir, `box-adb-${t.platform}`);
    const binDir = path.join(pkgDir, 'bin');
    fs.mkdirSync(binDir, { recursive: true });

    let binSrc;
    let mirrorSrc;
    if (t.archive === 'macos') {
      binSrc = path.join(work, `box-adb-${t.platform}`);
      mirrorSrc = path.join(work, `box-mirror-${t.platform}`);
      execFileSync('lipo', ['-thin', t.lipoArch, path.join(macosDir, 'box-adb'), '-output', binSrc]);
      execFileSync('lipo', ['-thin', t.lipoArch, path.join(macosDir, 'box-mirror'), '-output', mirrorSrc]);
    } else if (t.archive === 'linux') {
      binSrc = path.join(linuxDir, 'box-adb');
      mirrorSrc = path.join(linuxDir, 'box-mirror');
    } else {
      binSrc = path.join(windowsDir, `box-adb${t.exe}`);
      mirrorSrc = path.join(windowsDir, `box-mirror${t.mirrorExe}`);
    }

    const destBin = path.join(binDir, `box-adb${t.exe}`);
    const destMirror = path.join(binDir, `box-mirror${t.mirrorExe}`);
    fs.copyFileSync(binSrc, destBin);
    fs.copyFileSync(mirrorSrc, destMirror);
    if (!t.exe) {
      fs.chmodSync(destBin, 0o755);
      fs.chmodSync(destMirror, 0o755);
    }

    const pkgMeta = {
      name: pkgName,
      version,
      description: `Prebuilt box-adb and box-mirror binaries for ${t.npmOs}/${t.npmCpu}.`,
      license: rootPkg.license,
      repository: rootPkg.repository,
      homepage: rootPkg.homepage,
      bugs: rootPkg.bugs,
      os: [t.npmOs],
      cpu: [t.npmCpu],
      files: ['bin/'],
      preferUnplugged: true,
      publishConfig: { access: 'public' },
    };
    fs.writeFileSync(path.join(pkgDir, 'package.json'), JSON.stringify(pkgMeta, null, 2) + '\n');
    optionalDeps[pkgName] = version;
  }

  const mainOut = path.join(outDir, 'box-adb');
  fs.mkdirSync(path.join(mainOut, 'bin'), { recursive: true });
  fs.copyFileSync(path.resolve('npm/box-adb/bin/box-adb.js'), path.join(mainOut, 'bin/box-adb.js'));
  fs.chmodSync(path.join(mainOut, 'bin/box-adb.js'), 0o755);
  fs.copyFileSync(path.resolve('npm/box-adb/README.md'), path.join(mainOut, 'README.md'));
  fs.copyFileSync(path.resolve('LICENSE'), path.join(mainOut, 'LICENSE'));
  fs.copyFileSync(path.resolve('NOTICE'), path.join(mainOut, 'NOTICE'));

  const syncedRootPkg = { ...rootPkg, version, optionalDependencies: optionalDeps };
  fs.writeFileSync(path.join(mainOut, 'package.json'), JSON.stringify(syncedRootPkg, null, 2) + '\n');

  console.log(`Staged ${TARGETS.length + 1} npm packages (v${version}) in ${outDir}`);
} finally {
  fs.rmSync(work, { recursive: true, force: true });
}
