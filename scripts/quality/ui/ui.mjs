// Walks the real launcher interface in Microsoft Edge, the engine WebView2 uses.
//   node ui.mjs --dist <built launcher/dist> --out <folder>
// Reports page errors, pages that do not open, horizontal overflow, keyboard focus, settings that
// are changed but not sent, and WCAG A/AA findings from axe-core. The system side is simulated.
import { createServer } from 'node:http'
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { extname, join, resolve, sep } from 'node:path'
import { parseArgs } from 'node:util'
import { chromium } from 'playwright-core'
import { AxeBuilder } from '@axe-core/playwright'
import { bridge, responses } from './mock.mjs'

const repo = resolve(import.meta.dirname, '..', '..', '..')
const { values: opt } = parseArgs({ options: { dist: { type: 'string', default: join(repo, 'launcher', 'dist') }, out: { type: 'string', default: join(repo, 'target', 'quality', 'ui') } } })
const TABS = ['Home', 'Settings', 'Saves', 'Mods', 'System', 'Benchmark', 'Logs']
const LANGUAGES = ['en', 'es', 'de', 'ar', 'ja', 'ru']
const SIZES = [[1000, 620], [1240, 760], [1920, 1080]] // smallest allowed, default, full screen

const dist = resolve(opt.dist)
if (!existsSync(join(dist, 'index.html'))) throw Error('Build the interface first: pnpm --dir launcher build')
mkdirSync(opt.out, { recursive: true })
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.png': 'image/png', '.jpg': 'image/jpeg', '.webp': 'image/webp', '.woff2': 'font/woff2', '.json': 'application/json' }
const server = createServer((request, reply) => {
  const path = decodeURIComponent(new URL(request.url, 'http://x').pathname)
  const file = resolve(dist, '.' + (path === '/' ? '/index.html' : path))
  if (!file.startsWith(dist + sep) || !existsSync(file)) return reply.writeHead(404).end()
  reply.writeHead(200, { 'content-type': TYPES[extname(file)] || 'application/octet-stream' }).end(readFileSync(file))
})
await new Promise(done => server.listen(0, '127.0.0.1', done))
const origin = `http://127.0.0.1:${server.address().port}`

const failures = [], a11y = new Map(), timings = {}
const fail = (check, where, detail) => failures.push({ check, where, detail: String(detail).slice(0, 400) })
const browser = await chromium.launch({ channel: 'msedge', headless: true })
let checks = 0
const expect = (ok, check, where, detail = '') => { checks++; if (!ok) fail(check, where, detail) }

async function open(language, [width, height]) {
  const context = await browser.newContext({ viewport: { width, height }, reducedMotion: 'reduce' })
  // Only this local server is reachable: the interface must not need the network.
  await context.route(url => url.origin !== origin && url.protocol.startsWith('http'), route => { fail('network', language, route.request().url()); return route.abort() })
  const page = await context.newPage(), where = `${language} ${width}x${height}`
  page.on('pageerror', error => fail('page-error', where, error.stack || error))
  await page.addInitScript(bridge, responses(repo, language))
  const started = performance.now()
  await page.goto(origin)
  await page.locator('.nv').first().waitFor({ state: 'visible' })
  timings[where] = Math.round(performance.now() - started)
  await page.locator('#boot-splash').waitFor({ state: 'detached' })
  return { page, context, where }
}

/** Home and the four main pages are in the bar. The others are sections of System. */
async function go(page, tab) {
  if (tab === 'Home') await page.locator('.nv-home').click({ timeout: 5000 })
  else {
    const button = page.locator(`[data-tab="${tab}"]:visible, [data-sub="${tab}"]:visible`).first()
    if (!await button.count()) await page.locator('#tab-System').click({ timeout: 5000 })
    await button.click({ timeout: 5000 })
  }
  await page.waitForTimeout(120)
}

async function layout(page, where) {
  const wide = await page.evaluate(() => {
    const root = document.documentElement
    if (root.scrollWidth <= innerWidth + 1) return null
    const worst = [...document.querySelectorAll('body *')].filter(e => e.getBoundingClientRect().right > innerWidth + 1)
      .map(e => `${e.tagName.toLowerCase()}.${[...e.classList].join('.')}`)
    return `${root.scrollWidth} px wide: ${worst.slice(0, 4).join(', ')}`
  })
  expect(!wide, 'overflow', where, wide)
}

try {
  // Every page, at the smallest, default and largest size.
  for (const size of SIZES) {
    const { page, context, where } = await open('en', size)
    for (const tab of TABS) {
      const at = `${tab} ${where}`
      try { await go(page, tab) } catch (error) { expect(false, 'page-opens', at, error.message.split('\n')[0]); continue }
      expect((await page.locator('#pane').innerText()).trim().length > 20, 'page-opens', at, 'the page is empty')
      await layout(page, at)
      if (size[0] === 1240) {
        await page.screenshot({ path: join(opt.out, `${tab.toLowerCase()}.png`) })
        const found = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
        for (const v of found.violations) {
          const entry = a11y.get(v.id) ?? { id: v.id, impact: v.impact, help: v.help, nodes: 0, pages: [], examples: [] }
          entry.nodes += v.nodes.length; entry.pages.push(tab)
          entry.examples.push(...v.nodes.slice(0, 2).map(n => `${tab}: ${n.target.join(' ')} | ${(n.any[0] ?? n.all[0] ?? n.none[0])?.message ?? ''}`))
          a11y.set(v.id, entry)
        }
      }
    }
    if (size[0] === 1240) {
      const missing = await page.evaluate(() => [...window.__unanswered])
      expect(!missing.length, 'simulated-calls', where, `the simulation has no answer for ${missing.join(', ')}`)
    }
    await context.close()
  }
  // Long and right-to-left languages at the smallest window, where text runs out of room first.
  await Promise.all(LANGUAGES.filter(l => l !== 'en').map(async language => {
    const { page, context, where } = await open(language, SIZES[0])
    for (const tab of ['Home', 'Settings', 'System']) { await go(page, tab); await layout(page, `${tab} ${where}`) }
    if (language === 'ar') expect(await page.evaluate(() => getComputedStyle(document.documentElement).direction) === 'rtl', 'right-to-left', where)
    if (language === 'es') {
      await page.locator('#network-measure').click()
      const shown = await page.locator('.network-row').first().waitFor({ timeout: 4000 }).then(() => true, () => false)
      expect(shown, 'connection-check', where, 'the measurement shows no result')
      await layout(page, `Connection check ${where}`)
      await page.locator('#network-section').screenshot({ path: join(opt.out, 'connection-es.png') })
    }
    await context.close()
  }))
  // The keyboard alone reaches several controls and the focused one is marked.
  {
    const { page, context, where } = await open('en', SIZES[1])
    const seen = new Set(); let unmarked = 0
    for (let i = 0; i < 15; i++) {
      await page.keyboard.press('Tab')
      const at = await page.evaluate(() => { const e = document.activeElement, s = getComputedStyle(e)
        return { id: e.outerHTML.slice(0, 120), body: e === document.body, marked: e.matches(':focus-visible') && (s.outlineStyle !== 'none' || s.boxShadow !== 'none') } })
      if (!at.body) { seen.add(at.id); if (!at.marked) unmarked++ }
    }
    expect(seen.size >= 8, 'keyboard', where, `${seen.size} controls reached with 15 presses`)
    expect(unmarked === 0, 'focus-visible', where, `${unmarked} of 15 focused controls show no focus mark`)
    // A changed setting must reach the save call, not only the screen.
    await go(page, 'Settings')
    const choice = page.locator('#settings-content button[aria-pressed="false"]:visible:enabled, #settings-content [role="radio"][aria-checked="false"]:visible:enabled, #settings-content [role="switch"]:visible:enabled').first()
    if (await choice.count()) {
      await page.evaluate(() => { window.__calls.length = 0 })
      await choice.click()
      const sent = await page.waitForFunction(() => window.__calls.some(c => c.command.startsWith('save_')), null, { timeout: 4000 }).then(() => true, () => false)
      expect(sent, 'setting-saved', where, 'a setting was changed and no save call followed')
    } else expect(false, 'setting-saved', where, 'no changeable setting was found')
    await context.close()
  }
} finally { await browser.close(); server.close() }

const report = { simulated: true, engine: `Edge ${browser.version()}`, checks, failures, accessibility: [...a11y.values()], firstPaintMs: timings }
writeFileSync(join(opt.out, 'report.json'), JSON.stringify(report, null, 2))
console.log(JSON.stringify({ checks, failures: failures.length, a11yRules: a11y.size, a11yNodes: [...a11y.values()].reduce((n, v) => n + v.nodes, 0) }))
