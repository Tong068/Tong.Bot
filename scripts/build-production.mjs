import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

process.chdir(fileURLToPath(new URL('../', import.meta.url)));
const cache = 'web/node_modules/.cache/tong-production';
const digest = data => createHash('sha256').update(data).digest('hex');
const read = path => existsSync(path) ? readFileSync(path, 'utf8') : '';

function run(command, ...args) {
  console.log(`> ${command} ${args.join(' ')}`);
  const result = spawnSync(command, args, { stdio: 'inherit' });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

// 同时校验文件名和内容，覆盖未提交文件、删除、重命名和压缩副本损坏。
function treeDigest(root) {
  const files = [];
  function visit(dir) {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (dir === 'web' && ['node_modules', 'dist', 'coverage', 'test-results'].includes(entry.name)) continue;
      const path = `${dir}/${entry.name}`;
      if (entry.isDirectory()) visit(path);
      else files.push(`${digest(readFileSync(path))} ${path}`);
    }
  }
  visit(root);
  return digest(JSON.stringify(files.sort()));
}

// 安装标记放在 node_modules 内，手动执行 npm ci 后不会沿用旧的构建结果。
function dependencyKey() {
  return digest(JSON.stringify([
    process.version, process.platform, process.arch,
    readFileSync('web/package.json', 'utf8'), readFileSync('web/package-lock.json', 'utf8'),
    read('web/.npmrc'), read('web/node_modules/.package-lock.json'),
  ]));
}

const toolsInstalled = ['vite', 'tsc'].every(name => existsSync(`web/node_modules/.bin/${name}`));
if (!toolsInstalled || read(`${cache}/deps`) !== dependencyKey()) {
  run('npm', 'ci', '--prefix', 'web', '--include=dev', '--ignore-scripts', '--prefer-offline', '--no-audit', '--no-fund');
  mkdirSync(cache, { recursive: true });
  writeFileSync(`${cache}/deps`, dependencyKey());
}

function webKey() {
  const env = Object.keys(process.env).filter(key => key.startsWith('VITE_') || key === 'NODE_ENV').sort();
  return digest(JSON.stringify([
    treeDigest('web'), dependencyKey(), digest(readFileSync(new URL(import.meta.url))),
    env.map(key => [key, process.env[key]]),
  ]));
}

const inputs = webKey();
const stamp = `${cache}/web`;
if (existsSync('web/dist/index.html') && read(stamp) === `${inputs}:${treeDigest('web/dist')}`) {
  console.log('网页输入和产物校验通过，复用 web/dist。');
} else {
  run('npm', 'run', 'build', '--prefix', 'web');
  if (!existsSync('web/dist/index.html') || inputs !== webKey()) {
    throw new Error('网页入口缺失或构建期间输入发生变化，请重新构建。');
  }
  writeFileSync(stamp, `${inputs}:${treeDigest('web/dist')}`);
}

// 始终由 Cargo 校验依赖和源码；默认沿用生产机的单任务限制。
run('cargo', 'build', '--locked', '--release', '-j', process.env.CARGO_BUILD_JOBS ?? '1',
  '-p', 'tong-server', '-p', 'tong-media-tool');
