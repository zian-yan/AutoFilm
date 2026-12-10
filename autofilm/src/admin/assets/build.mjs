// AutoFilm 管理面板前端资源构建。
//
// 产物写入 dist/ 并提交到仓库：这样 `cargo build`、Dockerfile 与发布流水线都不需要 Node，
// 只有改前端源码的贡献者才需要 `npm install && npm run build`。
//
// 用法：
//   npm run build    生成/更新 dist/
//   npm run check    只校验 dist/ 是否与源文件一致（CI 用，不一致时退出码 1）

import { build } from 'esbuild';
import { existsSync } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';

const BANNER = '/* 由 esbuild 生成，请编辑 assets/ 下的源文件后运行 npm run build。 */';

const builds = [
  { entry: 'app.js', outfile: 'dist/app.js', kind: 'js' },
  { entry: 'login.js', outfile: 'dist/login.js', kind: 'js' },
  { entry: 'app.css', outfile: 'dist/app.css', kind: 'css' },
  { entry: 'login.css', outfile: 'dist/login.css', kind: 'css' },
];

const results = await Promise.all(
  builds.map(async (item) => {
    const options = {
      entryPoints: [item.entry],
      write: false,
      bundle: true,
      minify: true,
      target: ['chrome100', 'safari15', 'firefox100'],
      legalComments: 'none',
      // 面板文案全是中文：默认会被转义成 \uXXXX，体积翻倍且不可读。
      charset: 'utf8',
      banner: item.kind === 'js' ? { js: BANNER } : { css: BANNER },
    };
    if (item.kind === 'js') options.format = 'iife';
    const output = await build(options);
    return { ...item, contents: Buffer.from(output.outputFiles[0].contents) };
  }),
);

if (process.argv.includes('--check')) {
  const stale = [];
  for (const item of results) {
    const current = existsSync(item.outfile) ? await readFile(item.outfile) : null;
    if (!current || !current.equals(item.contents)) stale.push(item.outfile);
  }
  if (stale.length) {
    console.error(`以下产物与源文件不一致：\n  ${stale.join('\n  ')}`);
    console.error('请在该目录运行 `npm install && npm run build` 并提交 dist/。');
    process.exit(1);
  }
  console.log('dist/ 与源文件一致');
} else {
  await mkdir('dist', { recursive: true });
  for (const item of results) {
    await writeFile(item.outfile, item.contents);
    console.log(`${item.outfile}  ${(item.contents.length / 1024).toFixed(1)} KiB`);
  }
}
