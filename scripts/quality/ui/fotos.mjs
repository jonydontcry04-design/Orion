// Pictures of the interface in Spanish, for looking at it: node fotos.mjs <dist> <out> [WxH] [intro]
import { createServer } from 'node:http'
import { existsSync, mkdirSync, readFileSync } from 'node:fs'
import { extname, join, resolve } from 'node:path'
import { chromium } from 'playwright-core'
import { bridge, responses } from './mock.mjs'
const [dist, out, size = '1440x900', intro] = process.argv.slice(2), [width, height] = size.split('x').map(Number)
const repo = resolve(import.meta.dirname, '..', '..', '..')
mkdirSync(out, { recursive: true })
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.png': 'image/png', '.jpg': 'image/jpeg', '.webp': 'image/webp', '.woff2': 'font/woff2' }
const server = createServer((q, r) => {
  const file = join(dist, new URL(q.url, 'http://x').pathname.replace(/^\/$/, '/index.html'))
  if (!existsSync(file)) return r.writeHead(404).end()
  r.writeHead(200, { 'content-type': TYPES[extname(file)] ?? 'application/octet-stream' }).end(readFileSync(file))
})
await new Promise(done => server.listen(0, '127.0.0.1', done))
const browser = await chromium.launch({ channel: 'msedge', headless: true, args: ['--use-angle=d3d11', '--enable-gpu'] })
const page = await (await browser.newContext({ viewport: { width, height }, reducedMotion: intro ? 'no-preference' : 'reduce' })).newPage()
page.on('pageerror', e => console.log('ERROR', e.message))
page.on('console', m => m.type() === 'error' && console.log('CONSOLE', m.text()))
const table = responses(repo, 'es')
if (process.env.UI_FIRST_RUN) table.bootstrap = { ...table.bootstrap, firstRun: true }
if (process.env.UI_MEMORY) table.live_usage = { ...table.live_usage, vramUsed: 7.8 * 2 ** 30, ramUsed: 28 * 2 ** 30 }
await page.addInitScript(bridge, table)
await page.goto(`http://127.0.0.1:${server.address().port}`)
if (intro) for (let i = 0; i < 6; i++) { await page.screenshot({ path: join(out, `intro-${i}.png`) }); await page.waitForTimeout(300) }
await page.locator('#boot-splash').waitFor({ state: 'detached' })
await page.waitForTimeout(500)
await page.screenshot({ path: join(out, 'Home.png') })
if (!intro) {
  await page.locator('#canvas').evaluate(c => c.scrollTo(0, 9999)); await page.waitForTimeout(150)
  await page.screenshot({ path: join(out, 'Home-abajo.png') })
  for (const [name, button] of [['Avisos', '.notif-btn'], ['Menu', '#launch-more']]) {
    await page.locator(button).click(); await page.waitForTimeout(300)
    await page.screenshot({ path: join(out, name + '.png') }); await page.keyboard.press('Escape')
  }
}
if (!intro) {
  await page.locator('.nav [data-link="orion-support"], .nav .orion-link').last().click(); await page.waitForTimeout(300)
  await page.screenshot({ path: join(out, 'Apoyo.png') }); await page.keyboard.press('Escape')
}
if (!intro) for (const tab of ['Settings', 'Saves', 'Mods', 'System', 'Benchmark', 'Logs']) {
  const b = page.locator(`[data-tab="${tab}"]:visible, [data-sub="${tab}"]:visible`).first()
  if (!await b.count()) await page.locator('#tab-System').click()
  await b.click(); await page.waitForTimeout(250)
  await page.screenshot({ path: join(out, `${tab}.png`) })
}
await browser.close(); server.close()
