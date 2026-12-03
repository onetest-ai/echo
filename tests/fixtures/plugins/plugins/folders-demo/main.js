// A test plugin (tests/cases/plugins/TC-251, TC-252): a thread's folders from echo.read('threads'), read through ctx.fs
// without a pick; each command answers {error} instead of throwing, for the case to read.
export function apply(ctx) {
  const t = (f) => async (a) => { try { return await f(a || {}) } catch (e) { return { error: String((e && e.message) || e) } } }
  ctx.command('folders', t(async ({ thread }) => ((await ctx.echo.read('threads')).find((x) => x.id === thread) || {}).folders))
  ctx.command('read', t(({ root, path }) => ctx.fs.read(root, path)))
  ctx.command('walk', t(async ({ root }) => (await ctx.fs.walk(root, {})).map((f) => f.path).sort()))
  ctx.command('search', t(async ({ root, text }) => (await ctx.fs.search(root, text)).map((h) => h.path).sort()))
  ctx.command('stat', t(({ root, path }) => ctx.fs.stat(root, path)))
  ctx.command('write', t(({ root }) => ctx.fs.write(root, 'new.md', 'x')))
}
