#!/usr/bin/env node
'use strict';

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const PACKAGE_ROOT = path.resolve(__dirname, '..');
const AUDITOR_PAYLOAD = path.join(PACKAGE_ROOT, 'package', '.auditor');
const BASH = process.env.BASH || 'bash';
const DEFAULT_WORKSPACE = path.join(os.homedir(), '.audit');

function readFileOr(file, fallback = '') {
  try {
    return fs.readFileSync(file, 'utf8');
  } catch {
    return fallback;
  }
}

function packageMetadata() {
  try {
    return JSON.parse(readFileOr(path.join(PACKAGE_ROOT, 'package.json'), '{}'));
  } catch {
    return {};
  }
}

function workflowVersion() {
  const marker = readFileOr(path.join(PACKAGE_ROOT, 'VERSION')).trim();
  return marker || packageMetadata().version || '0.0.0';
}

function manifestVersion() {
  const text = readFileOr(path.join(AUDITOR_PAYLOAD, 'manifest.toml'));
  const match = text.match(/^version\s*=\s*"([^"]+)"/m);
  return match ? match[1] : null;
}

function expandHome(value) {
  if (value === '~') return os.homedir();
  if (value.startsWith('~/')) return path.join(os.homedir(), value.slice(2));
  return value;
}

function resolveWorkspace(value) {
  return path.resolve(expandHome(value || process.env.AUDIT_HOME || DEFAULT_WORKSPACE));
}

function auditorDir(workspace) {
  return path.join(workspace, '.auditor');
}

function defaultDatabaseUrl(workspace) {
  const databasePath = path.join(workspace, 'state', 'immunefy.sqlite');
  const encodedPath = path.resolve(databasePath).split(path.sep).map(encodeURIComponent).join(path.sep);
  return `sqlite://${encodedPath}?mode=rwc`;
}

function rustEnvironment(workspace, base = process.env) {
  return {
    ...base,
    AUDIT_HOME: workspace,
    DATABASE_URL: base.DATABASE_URL || defaultDatabaseUrl(workspace),
  };
}

function rustBinaryPath() {
  const binaryName = process.platform === 'win32' ? 'immunefy-workflow.exe' : 'immunefy-workflow';
  const bundled = path.join(PACKAGE_ROOT, 'prebuilt', `${process.platform}-${process.arch}`, binaryName);
  if (fs.existsSync(bundled)) return bundled;
  return path.join(
    PACKAGE_ROOT,
    'rust',
    'target',
    'release',
    binaryName,
  );
}

function runRust(workspace, label, args, env = rustEnvironment(workspace)) {
  const binary = rustBinaryPath();
  if (fs.existsSync(binary)) {
    step(label, binary, args, { cwd: path.join(PACKAGE_ROOT, 'rust'), env });
    return;
  }
  const cargo = findExecutable('cargo');
  if (!cargo) fail('the Rust toolchain (cargo) is required for this Laravel Rust command');
  step(label, cargo, [
    'run',
    '--quiet',
    '--manifest-path',
    path.join(PACKAGE_ROOT, 'rust', 'Cargo.toml'),
    '--',
    ...args,
  ], { cwd: path.join(PACKAGE_ROOT, 'rust'), env });
}

function scriptPath(workspace, name) {
  return path.join(auditorDir(workspace), 'scripts', name);
}

function fail(message, code = 1) {
  console.error(`error: ${message}`);
  process.exit(code);
}

function step(label, command, args, options = {}) {
  console.log(`\n==> ${label}`);
  const result = spawnSync(command, args, { stdio: 'inherit', ...options });
  if (result.error) {
    fail(`${label}: ${result.error.message}`);
  }
  if (result.status !== 0) {
    process.exit(result.status === null ? 1 : result.status);
  }
}

function runtimeEnvironment(workspace) {
  const config = path.join(auditorDir(workspace), 'config.env');
  let metadata;
  try {
    metadata = fs.lstatSync(config);
  } catch (error) {
    if (error.code === 'ENOENT') return rustEnvironment(workspace);
    fail(`could not inspect runtime configuration ${config}: ${error.message}`);
  }
  if (!metadata.isFile() || metadata.isSymbolicLink()) {
    fail(`runtime configuration must be a regular file: ${config}`);
  }
  const result = spawnSync(BASH, ['-c', 'set -a; source "$1" && env -0', 'immunefy-config', config], {
    encoding: 'buffer',
    env: { ...process.env, AUDIT_HOME: workspace },
  });
  if (result.error) fail(`loading ${config}: ${result.error.message}`);
  if (result.status !== 0) fail(`could not load runtime configuration: ${config}`);

  const env = {};
  for (const entry of result.stdout.toString().split('\0')) {
    if (!entry) continue;
    const separator = entry.indexOf('=');
    if (separator > 0) env[entry.slice(0, separator)] = entry.slice(separator + 1);
  }
  env.AUDIT_HOME = workspace;
  env.AUDITOR_DIR = auditorDir(workspace);
  env.DATABASE_URL = env.DATABASE_URL || defaultDatabaseUrl(workspace);
  return env;
}

function ensureInstalled(workspace) {
  const auditor = auditorDir(workspace);
  const manifest = path.join(auditor, 'manifest.toml');
  let auditorMetadata;
  let manifestMetadata;
  try {
    auditorMetadata = fs.lstatSync(auditor);
    manifestMetadata = fs.lstatSync(manifest);
  } catch (error) {
    if (error.code !== 'ENOENT') {
      fail(`could not inspect installation at ${auditor}: ${error.message}`);
    }
    fail(
      `no installation found at ${auditorDir(workspace)}\n` +
        `Run: immunefy-workflow install --workspace "${workspace}"`,
    );
  }
  if (!auditorMetadata.isDirectory() || auditorMetadata.isSymbolicLink()) {
    fail(`installed .auditor path must be a regular directory: ${auditor}`);
  }
  if (!manifestMetadata.isFile() || manifestMetadata.isSymbolicLink()) {
    fail(`installed package manifest must be a regular file: ${manifest}`);
  }
}

function installedScript(workspace, name) {
  const target = scriptPath(workspace, name);
  if (!fs.existsSync(target)) {
    fail(`missing installed script: ${target}`);
  }
  return target;
}

function printHelp(stream = process.stdout) {
  stream.write(`bbWorkflow ${workflowVersion()}

Install and operate a per-user Immunefi audit workflow.

Usage:
  bbWorkflow <command> [options]

Commands:
  install [workspace]     Install the .auditor payload into the workspace
  setup                   Provision the upstream MCP/audit tools and Rust Knowledge index
  register [--refresh]    Render Codex agents/skills and register MCP servers
  bootstrap               install + setup + register in one go
  start                   Start the serial background workflow timer
  stop                    Stop the background workflow timer
  update [workspace]      Safely update an existing installation
  migrate                 Apply pending Rust database migrations
  import-legacy           Import existing protocol and audit queue data
  run                     Recover workflows, advance one phase, and process its queue
  audit:list              Inspect durable audit-unit status from SQLite
  audit:summary           Summarize queue progress and completed assets
  audit:run <unit-id>     Start or restart one audit unit by database ID
  audit:skip <unit-id>    Skip a blocked unit with an operator reason
  protocol:discover        Discover one actionable Immunefi protocol
  protocol:prepare <id>    Prepare the selected protocol scope and repositories
  repositories:prepare <id> Prepare or verify pinned protocol repositories
  legacy:inspect           Inspect legacy workspace data without changing it
  workflow:list           Inspect durable workflow runs from SQLite
  workflow:show <run-id>  Inspect one durable workflow run
  workflow:retry <run-id> Continue a failed workflow from its last failed step
  workflow:cancel <id>    Cancel an unfinished workflow run
  knowledge:sync          Sync the historical corpus and verify/build its Rust index
  timer                   Alias for start
  doctor [--strict]       Check prerequisites and installation state

Options:
  -w, --workspace <dir>   Audit workspace (default: $AUDIT_HOME or ~/.audit)
      --run-dir <dir>     Optional Knowledge preflight artifact directory
      --status <status>   Filter audit:list by queue status
      --protocol-id <id>  Limit audit:list or audit:summary to one protocol
      --reason <text>     Required for audit:skip; optional for workflow:cancel
  -h, --help              Show this help
  -v, --version           Show the workflow version

Examples:
  bbWorkflow start
  bbWorkflow stop
  bbWorkflow audit:list --workspace ~/audit
  bbWorkflow audit:skip 42 --reason "out of current scope"
`);
}

function parseArgs(argv) {
  const options = { workspace: null, runDir: null, reason: null, strict: false, refresh: false, help: false, version: false };
  const positional = [];
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '-h' || arg === '--help') {
      options.help = true;
    } else if (arg === '-v' || arg === '--version') {
      options.version = true;
    } else if (arg === '--strict') {
      options.strict = true;
    } else if (arg === '--refresh') {
      options.refresh = true;
    } else if (arg === '--run-dir') {
      index += 1;
      if (index >= argv.length) fail('--run-dir requires a directory', 2);
      options.runDir = argv[index];
    } else if (arg === '--status') {
      index += 1;
      if (index >= argv.length) fail('--status requires a value', 2);
      options.status = argv[index];
    } else if (arg === '--protocol-id') {
      index += 1;
      if (index >= argv.length) fail('--protocol-id requires a value', 2);
      options.protocolId = argv[index];
    } else if (arg === '--reason') {
      index += 1;
      if (index >= argv.length) fail('--reason requires a value', 2);
      options.reason = argv[index];
    } else if (arg === '-w' || arg === '--workspace') {
      index += 1;
      if (index >= argv.length) fail('--workspace requires a directory', 2);
      options.workspace = argv[index];
    } else if (arg.startsWith('--workspace=')) {
      options.workspace = arg.slice('--workspace='.length);
      if (!options.workspace) fail('--workspace requires a directory', 2);
    } else if (arg.startsWith('-')) {
      fail(`unknown option: ${arg}`, 2);
    } else {
      positional.push(arg);
    }
  }
  return { options, positional };
}

function commandInstall(workspace) {
  runRust(
    workspace,
    'installing audit payload with Laravel Rust',
    [
      'package:install',
      '--package-root',
      PACKAGE_ROOT,
      '--workspace',
      workspace,
    ],
  );
  console.log(`\nInstalled into ${auditorDir(workspace)}`);
  console.log('Next: bbWorkflow setup && bbWorkflow register');
}

function commandSetup(workspace) {
  ensureInstalled(workspace);
  runRust(workspace,
    'provisioning runtime with Laravel Rust',
    [
      'setup:runtime',
      '--workspace',
      workspace,
      '--package-root',
      PACKAGE_ROOT,
      '--node',
      process.execPath,
      '--cli',
      path.join(PACKAGE_ROOT, 'bin', 'cli.js'),
    ],
  );
  console.log('\nNext: review config.env, then run bbWorkflow register');
}

function commandRegister(workspace, refresh) {
  ensureInstalled(workspace);
  const args = [
    'register:codex',
    '--workspace',
    workspace,
    '--package-root',
    PACKAGE_ROOT,
  ];
  if (refresh) args.push('--refresh');
  runRust(workspace, 'registering Codex agents, skills, and MCP servers with Laravel Rust', args);
}

function commandBootstrap(workspace) {
  const installed = fs.existsSync(path.join(auditorDir(workspace), 'manifest.toml'));
  if (installed) {
    runWorkspaceUpdate(workspace);
  } else {
    commandInstall(workspace);
    commandSetup(workspace);
    commandMigrate(workspace);
    if (hasLegacyData(workspace) &&
        !fs.existsSync(path.join(workspace, 'state', '.legacy-imported-v1')) &&
        !fs.existsSync(path.join(workspace, 'state', '.rust-runner-initialized-v1'))) {
      console.log(`\nLegacy protocol data was found. Import it before auditing with: bbWorkflow import-legacy --workspace "${workspace}"`);
    }
    commandRegister(workspace, false);
  }
  console.log('\nBootstrap complete.');
  console.log(`Review ${path.join(auditorDir(workspace), 'config.env')}, then run: bbWorkflow start`);
}

function compareVersions(left, right) {
  const normalize = (value) =>
    String(value || '')
      .trim()
      .replace(/^v/, '')
      .split('-')[0]
      .split('.')
      .map((part) => Number.parseInt(part, 10) || 0);
  const a = normalize(left);
  const b = normalize(right);
  const length = Math.max(a.length, b.length);
  for (let index = 0; index < length; index += 1) {
    const difference = (a[index] || 0) - (b[index] || 0);
    if (difference !== 0) return difference > 0 ? 1 : -1;
  }
  return 0;
}

function isNpmGlobalInstall() {
  try {
    const normalized = fs.realpathSync(PACKAGE_ROOT).split(path.sep).join('/');
    return normalized.endsWith('/node_modules/bbworkflow');
  } catch {
    return false;
  }
}

function selfUpdateIfNewer() {
  if (process.env.BBWORKFLOW_UPDATE_CHILD === '1') return false;
  if (!isNpmGlobalInstall()) return false;
  const npm = process.platform === 'win32' ? 'npm.cmd' : 'npm';
  const view = spawnSync(npm, ['view', 'bbworkflow', 'version'], { encoding: 'utf8' });
  if (view.error || view.status !== 0) {
    console.warn(
      `Could not check the latest bbworkflow package version; continuing with workspace update only: ${
        (view.error ? view.error.message : view.stderr || '').trim()
      }`,
    );
    return false;
  }
  const latest = view.stdout.trim();
  const current = workflowVersion();
  if (!latest || compareVersions(latest, current) <= 0) return false;
  console.log(`Updating bbworkflow package ${current} -> ${latest}...`);
  const install = spawnSync(
    npm,
    ['install', '-g', `bbworkflow@${latest}`, '--ignore-scripts'],
    { stdio: 'inherit' },
  );
  if (install.error || install.status !== 0) {
    fail(
      `failed to install bbworkflow@${latest}: ${
        install.error ? install.error.message : `npm exited with status ${install.status}`
      }`,
      1,
    );
  }
  return true;
}

function runWorkspaceUpdate(workspace) {
  ensureInstalled(workspace);
  runRust(
    workspace,
    'safely updating the installed .auditor payload with Laravel Rust',
    [
      'package:update',
      '--package-root',
      PACKAGE_ROOT,
      '--workspace',
      workspace,
    ],
  );
  commandSetup(workspace);
  commandMigrate(workspace);
  commandRegister(workspace, true);
  console.log('\nUpdate complete.');
  console.log(`Review ${path.join(auditorDir(workspace), 'config.env')}, then run: bbWorkflow start`);
}

function commandUpdate(workspace) {
  if (selfUpdateIfNewer()) {
    const cli = path.join(PACKAGE_ROOT, 'bin', 'cli.js');
    const result = spawnSync(
      process.execPath,
      [cli, 'update', '--workspace', workspace],
      {
        stdio: 'inherit',
        env: { ...process.env, BBWORKFLOW_UPDATE_CHILD: '1' },
      },
    );
    if (result.error) {
      fail(`failed to run updated bbWorkflow CLI: ${result.error.message}`, 1);
    }
    process.exit(result.status === null ? 1 : result.status);
  }
  runWorkspaceUpdate(workspace);
}

function commandMigrate(workspace) {
  ensureInstalled(workspace);
  fs.mkdirSync(path.join(workspace, 'state'), { recursive: true });
  runRust(
    workspace,
    'applying pending Laravel Rust database migrations',
    ['migrate', '--force'],
    runtimeEnvironment(workspace),
  );
}

function commandImportLegacy(workspace) {
  ensureInstalled(workspace);
  fs.mkdirSync(path.join(workspace, 'state'), { recursive: true });
  commandMigrate(workspace);
  runRust(workspace, 'importing existing workspace data into the Laravel Rust database', [
    'legacy:import',
    '--workspace',
    workspace,
  ], runtimeEnvironment(workspace));
}

function hasLegacyData(workspace) {
  const protocols = path.join(workspace, 'protocols');
  if (!fs.existsSync(protocols)) return false;
  return fs.readdirSync(protocols, { withFileTypes: true }).some((entry) =>
    entry.isDirectory() && fs.existsSync(path.join(protocols, entry.name, 'scope', 'manifest.json')),
  );
}

function commandRun(workspace) {
  ensureInstalled(workspace);
  if (!fs.existsSync(path.join(auditorDir(workspace), 'config.env'))) {
    fail(`runtime configuration is missing; run bbWorkflow setup --workspace "${workspace}" first`);
  }
  fs.mkdirSync(path.join(workspace, 'state'), { recursive: true });
  commandMigrate(workspace);
  if (hasLegacyData(workspace) &&
      !fs.existsSync(path.join(workspace, 'state', '.legacy-imported-v1')) &&
      !fs.existsSync(path.join(workspace, 'state', '.rust-runner-initialized-v1'))) {
    fail(`legacy protocol data exists at ${path.join(workspace, 'protocols')}; import it first with: bbWorkflow import-legacy --workspace "${workspace}"`);
  }
  const env = runtimeEnvironment(workspace);
  runRust(
    workspace,
    'recovering interrupted durable workflows',
    ['workflow:recover'],
    env,
  );
  runRust(
    workspace,
    'starting the next Immunefy workflow phase',
    ['immunefy:run-next'],
    env,
  );
  runRust(
    workspace,
    'processing queued audit workflows',
    ['queue:work', '--stop-when-empty', '--queue=workflows,default'],
    env,
  );
  const marker = path.join(workspace, 'state', '.rust-runner-initialized-v1');
  try {
    fs.writeFileSync(marker, 'Rust workflow runner initialized.\n', { flag: 'wx' });
  } catch (error) {
    if (error.code !== 'EEXIST') throw error;
  }
}

function commandInspect(workspace, artisanCommand, argument, extraArgs = []) {
  ensureInstalled(workspace);
  const args = [artisanCommand];
  if (argument) args.push(argument);
  args.push(...extraArgs);
  runRust(
    workspace,
    `inspecting Laravel Rust state with ${artisanCommand}`,
    args,
    runtimeEnvironment(workspace),
  );
}

function commandAuditRun(workspace, unitId) {
  ensureInstalled(workspace);
  runRust(
    workspace,
    `starting audit unit ${unitId} with Laravel Rust`,
    ['audit:run', unitId, '--workspace', workspace],
    runtimeEnvironment(workspace),
  );
}

function commandAuditSkip(workspace, unitId, reason) {
  ensureInstalled(workspace);
  runRust(
    workspace,
    `skipping blocked audit unit ${unitId} with Laravel Rust`,
    ['audit:skip', unitId, '--reason', reason],
    runtimeEnvironment(workspace),
  );
}

function commandWorkflow(workspace, artisanCommand, runId, reason) {
  ensureInstalled(workspace);
  if (artisanCommand === 'workflow:retry') {
    runRust(
      workspace,
      `restoring workflow prerequisites for ${runId}`,
      ['immunefy:prepare-workflow-retry', runId],
      runtimeEnvironment(workspace),
    );
  }
  const args = [artisanCommand, runId];
  if (artisanCommand === 'workflow:cancel') {
    args.push('--force');
    if (reason) args.push('--reason', reason);
  }
  runRust(
    workspace,
    `${artisanCommand === 'workflow:retry' ? 'retrying' : 'cancelling'} workflow ${runId}`,
    args,
    runtimeEnvironment(workspace),
  );
}

function commandKnowledgeSync(workspace, runDir) {
  ensureInstalled(workspace);
  const args = ['knowledge:sync', '--workspace', workspace];
  if (runDir) args.push('--run-dir', path.resolve(runDir));
  runRust(
    workspace,
    'synchronizing the Knowledge corpus and Rust RAG index',
    args,
    runtimeEnvironment(workspace),
  );
}

function commandTimer(workspace) {
  ensureInstalled(workspace);
  runRust(workspace,
    'starting the systemd user timer with Laravel Rust',
    [
      'timer:enable',
      '--workspace',
      workspace,
      '--node',
      process.execPath,
      '--cli',
      path.join(PACKAGE_ROOT, 'bin', 'cli.js'),
    ],
  );
}

function commandTimerStop(workspace) {
  ensureInstalled(workspace);
  runRust(workspace,
    'stopping the systemd user timer with Laravel Rust',
    [
      'timer:disable',
      '--workspace',
      workspace,
      '--node',
      process.execPath,
      '--cli',
      path.join(PACKAGE_ROOT, 'bin', 'cli.js'),
    ],
  );
}

function findExecutable(name) {
  if (name.includes(path.sep)) {
    try {
      fs.accessSync(name, fs.constants.X_OK);
      return name;
    } catch {
      return null;
    }
  }
  const extensions =
    process.platform === 'win32' ? (process.env.PATHEXT || '.EXE;.CMD;.BAT;.COM').split(';') : [''];
  for (const directory of (process.env.PATH || '').split(path.delimiter)) {
    if (!directory) continue;
    for (const extension of extensions) {
      const candidate = path.join(directory, `${name}${extension}`);
      try {
        fs.accessSync(candidate, fs.constants.X_OK);
        if (fs.statSync(candidate).isFile()) return candidate;
      } catch {
        // Keep looking.
      }
    }
  }
  return null;
}

function commandDoctor(workspace, strict) {
  const checks = [
    ['bash', BASH, 'shell for the installer and runner'],
    ['git', 'git', 'clone and pin protocol repositories'],
    ['python3', 'python3', 'upstream Immunefi MCP and audit-tool runtime'],
    ['python3.11', 'python3.11', 'pinned runtime provisioning'],
    ['uv', 'uv', 'pinned Python environments'],
    ['codex', 'codex', 'agent runtime'],
    ['systemctl', 'systemctl', 'start and stop the recurring user timer'],
  ];
  if (!fs.existsSync(rustBinaryPath())) {
    checks.splice(2, 0,
      ['cargo', 'cargo', 'build the Laravel Rust application'],
      ['rustc', 'rustc', 'Rust 1.99 or later to build the Laravel Rust application'],
    );
  }
  let missing = 0;

  console.log(`bbWorkflow ${workflowVersion()}`);
  console.log(`package   ${PACKAGE_ROOT}`);
  const nodeMajor = Number(process.versions.node.split('.')[0]);
  if (nodeMajor >= 16) {
    console.log(`ok    node          ${process.version}`);
  } else {
    missing += 1;
    console.log(`miss  node          ${process.version} (need >= 16)`);
  }
  for (const [label, executable, purpose] of checks) {
    const found = findExecutable(executable);
    if (label === 'rustc' && found) {
      const version = spawnSync(found, ['--version'], { encoding: 'utf8' });
      const match = version.status === 0 ? version.stdout.match(/rustc\s+(\d+)\.(\d+)/) : null;
      if (!match || Number(match[1]) < 1 || (Number(match[1]) === 1 && Number(match[2]) < 99)) {
        missing += 1;
        console.log(`miss  ${label.padEnd(12)}  ${found} (need Rust 1.99 or later)`);
        continue;
      }
      console.log(`ok    ${label.padEnd(12)}  ${version.stdout.trim()}`);
      continue;
    }
    if (found) {
      console.log(`ok    ${label.padEnd(12)}  ${found}`);
    } else {
      missing += 1;
      console.log(`miss  ${label.padEnd(12)}  (${purpose})`);
    }
  }

  const dir = auditorDir(workspace);
  const installed = fs.existsSync(path.join(dir, 'manifest.toml'));
  const configured = fs.existsSync(path.join(dir, 'config.env'));
  console.log(`\nworkspace ${workspace}`);
  console.log(`${installed ? 'ok  ' : 'miss'}  payload       ${installed ? dir : 'not installed'}`);
  console.log(
    `${configured ? 'ok  ' : 'miss'}  config.env    ${configured ? path.join(dir, 'config.env') : 'run setup first'}`,
  );

  const versions = [workflowVersion(), packageMetadata().version, manifestVersion()].filter(Boolean);
  if (new Set(versions).size > 1) {
    console.log(
      `warn  version mismatch: VERSION=${workflowVersion()} package.json=${packageMetadata().version} manifest.toml=${manifestVersion()}`,
    );
  }

  if (missing > 0 && strict) {
    fail(`${missing} prerequisite(s) missing`, 1);
  }
  return missing;
}

function main(argv) {
  const { options, positional } = parseArgs(argv);
  if (options.version) {
    console.log(workflowVersion());
    return 0;
  }

  const command = positional[0];
  if (options.help || !command) {
    printHelp(options.help ? process.stdout : process.stderr);
    return options.help ? 0 : 1;
  }
  if (options.reason && !['workflow:cancel', 'audit:skip'].includes(command)) {
    fail('--reason applies only to workflow:cancel or audit:skip', 2);
  }

  if (command === 'workflow:show') {
    if (positional.length !== 2) fail('workflow:show requires a workflow run ID', 2);
    commandInspect(resolveWorkspace(options.workspace), command, positional[1]);
    return 0;
  }
  if (command === 'audit:run') {
    if (positional.length !== 2) fail('audit:run requires exactly one audit-unit database ID', 2);
    commandAuditRun(resolveWorkspace(options.workspace), positional[1]);
    return 0;
  }
  if (command === 'audit:skip') {
    if (positional.length !== 2) fail('audit:skip requires exactly one audit-unit database ID', 2);
    if (!options.reason || !options.reason.trim()) fail('audit:skip requires a non-empty --reason', 2);
    commandAuditSkip(resolveWorkspace(options.workspace), positional[1], options.reason);
    return 0;
  }
  if (command === 'workflow:retry' || command === 'workflow:cancel') {
    if (positional.length !== 2) fail(`${command} requires exactly one workflow run ID`, 2);
    if (command === 'workflow:retry' && options.reason) fail('--reason applies only to workflow:cancel', 2);
    commandWorkflow(resolveWorkspace(options.workspace), command, positional[1], options.reason);
    return 0;
  }
  if (command === 'audit:list' || command === 'audit:summary' || command === 'workflow:list') {
    if (positional.length !== 1) fail(`${command} does not accept positional arguments`, 2);
    if (options.status && command !== 'audit:list') fail('--status applies only to audit:list', 2);
    if (options.protocolId && !['audit:list', 'audit:summary'].includes(command)) {
      fail('--protocol-id applies only to audit:list or audit:summary', 2);
    }
    if (options.status && !['pending', 'in_progress', 'done', 'blocked', 'skipped'].includes(options.status)) {
      fail(`invalid audit status: ${options.status}`, 2);
    }
    if (options.protocolId && !/^[1-9]\d*$/.test(options.protocolId)) {
      fail('--protocol-id must be a positive database ID', 2);
    }
    commandInspect(
      resolveWorkspace(options.workspace),
      command,
      undefined,
      [
        ...(options.status ? ['--status', options.status] : []),
        ...(options.protocolId ? ['--protocol-id', options.protocolId] : []),
      ],
    );
    return 0;
  }
  if (command === 'knowledge:sync') {
    if (positional.length !== 1) fail('knowledge:sync does not accept positional arguments', 2);
    commandKnowledgeSync(resolveWorkspace(options.workspace), options.runDir);
    return 0;
  }

  if (['protocol:discover', 'protocol:prepare', 'repositories:prepare', 'legacy:inspect'].includes(command)) {
    const requiresId = command === 'protocol:prepare' || command === 'repositories:prepare';
    if (positional.length !== (requiresId ? 2 : 1)) {
      fail(`${command} ${requiresId ? 'requires exactly one protocol database ID' : 'does not accept positional arguments'}`, 2);
    }
    const workspace = resolveWorkspace(options.workspace);
    ensureInstalled(workspace);
    const args = [command];
    if (requiresId) args.push(positional[1]);
    if (command !== 'protocol:discover') args.push('--workspace', workspace);
    runRust(workspace, `running ${command} with Laravel Rust`, args, runtimeEnvironment(workspace));
    return 0;
  }

  const extraWorkspace = command === 'install' || command === 'update' ? positional[1] : undefined;
  if (positional[1] && !extraWorkspace) {
    fail(`unexpected argument: ${positional[1]}`, 2);
  }
  if (positional.length > 2) {
    fail(`unexpected argument: ${positional[2]}`, 2);
  }

  const workspace = resolveWorkspace(options.workspace || extraWorkspace);
  switch (command) {
    case 'install':
      commandInstall(workspace);
      break;
    case 'setup':
      commandSetup(workspace);
      break;
    case 'register':
      commandRegister(workspace, options.refresh);
      break;
    case 'bootstrap':
      commandBootstrap(workspace);
      break;
    case 'update':
      commandUpdate(workspace);
      break;
    case 'migrate':
      commandMigrate(workspace);
      break;
    case 'import-legacy':
      commandImportLegacy(workspace);
      break;
    case 'run':
      commandRun(workspace);
      break;
    case 'start':
    case 'timer':
      commandTimer(workspace);
      break;
    case 'stop':
      commandTimerStop(workspace);
      break;
    case 'audit:list':
    case 'workflow:list':
      commandInspect(workspace, command);
      break;
    case 'knowledge:sync':
      commandKnowledgeSync(workspace, options.runDir);
      break;
    case 'doctor':
      commandDoctor(workspace, options.strict);
      break;
    default:
      fail(`unknown command: ${command}\nRun bbWorkflow --help`, 2);
  }
  return 0;
}

process.exitCode = main(process.argv.slice(2));
