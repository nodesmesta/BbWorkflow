#!/usr/bin/env node
'use strict';

const path = require('node:path');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');

if (process.env.npm_config_global !== 'true') {
  process.exit(0);
}

const packageRoot = path.resolve(__dirname, '..');
const binaryName = process.platform === 'win32' ? 'immunefy-workflow.exe' : 'immunefy-workflow';
const bundledBinary = path.join(packageRoot, 'prebuilt', `${process.platform}-${process.arch}`, binaryName);

if (fs.existsSync(bundledBinary)) {
  console.log(`Using bundled Laravel Rust executable for ${process.platform}-${process.arch}.`);
} else {
  const cargo = process.env.CARGO || 'cargo';
  const build = spawnSync(cargo, [
    'build',
    '--release',
    '--locked',
    '--manifest-path',
    path.join(packageRoot, 'rust', 'Cargo.toml'),
  ], {
    cwd: path.join(packageRoot, 'rust'),
    env: {
      ...process.env,
      CARGO_TARGET_DIR: path.join(packageRoot, 'rust', 'target'),
    },
    stdio: 'inherit',
  });

  if (build.error) {
    console.error(`error: no bundled binary for ${process.platform}-${process.arch}, and cargo could not build the Laravel Rust application: ${build.error.message}`);
    process.exit(1);
  }
  if (build.status !== 0) {
    process.exit(build.status === null ? 1 : build.status);
  }
}

const cli = path.join(__dirname, 'cli.js');
const result = spawnSync(process.execPath, [cli, 'bootstrap'], { stdio: 'inherit' });

if (result.error) {
  console.error(`error: global bootstrap failed: ${result.error.message}`);
  process.exit(1);
}

process.exit(result.status === null ? 1 : result.status);
