#!/usr/bin/env node
'use strict';

const fs = require('node:fs');
const path = require('node:path');

const binary = path.resolve(__dirname, '..', 'prebuilt', 'linux-x64', 'immunefy-workflow');
if (!fs.existsSync(binary)) {
  console.error('error: Linux x64 release binary is missing; run `npm run build:binary:linux-x64` before packing or publishing.');
  process.exit(1);
}

try {
  fs.accessSync(binary, fs.constants.X_OK);
} catch {
  console.error(`error: release binary is not executable: ${binary}`);
  process.exit(1);
}

const fd = fs.openSync(binary, 'r');
const header = Buffer.alloc(20);
try {
  fs.readSync(fd, header, 0, header.length, 0);
} finally {
  fs.closeSync(fd);
}

if (header[0] !== 0x7f || header.toString('ascii', 1, 4) !== 'ELF' || header.readUInt16LE(18) !== 62) {
  console.error(`error: expected an x86_64 Linux ELF executable at ${binary}`);
  process.exit(1);
}

console.log(`Verified Linux x64 release binary (${(fs.statSync(binary).size / 1024 / 1024).toFixed(1)} MiB).`);
