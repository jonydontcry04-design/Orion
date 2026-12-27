// One command for the checks that read the project instead of running the game.
//   node scripts/quality/run.mjs [--only secrets,deps,...] [--accept] [--list]
// A finding in baseline.json, with the reason it stays, does not fail the run. A new one does,
// and so does an accepted one with no reason. --accept adds what the checks that ran found, with
// the reason left empty for a person to write, so the change shows up in review.
// Everything runs on demand, one check at a time, and nothing is sent anywhere: the only
// downloads are the pinned tools and the public advisory database.
import { spawnSync } from 'node:child_process'
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join, relative } from 'node:path'
import { parseArgs } from 'node:util'
import { fileURLToPath } from 'node:url'
import { repo, tool } from './get-tools.mjs'

const out = join(repo, 'target', 'quality')
const ui = join(repo, 'scripts', 'quality', 'ui')
const slash = path => path.replaceAll('\\', '/')
const lines = text => text.split(/\r?\n/).filter(Boolean)
const jsonLines = text => lines(text).flatMap(line => { try { return [JSON.parse(line)] } catch { return [] } })

function run(program, args, { cwd = repo, ok = [0], shell = false } = {}) {
  const done = spawnSync(program, args, { cwd, encoding: 'utf8', maxBuffer: 1 << 28, shell, env: { ...process.env, NO_COLOR: '1' } })
  if (done.error) throw done.error
  if (!ok.includes(done.status)) throw Error(`${program.split(/[\\/]/).at(-1)} ended with ${done.status}: ${(done.stderr || done.stdout).slice(-600)}`)
  return done
}
const pnpm = (args, options) => run('pnpm', args, { shell: true, ...options })

export const parse = {
  deny: text => jsonLines(text).filter(d => d.type === 'diagnostic' && ['error', 'warning'].includes(d.fields.severity) && d.fields.code !== 'license-not-encountered').map(d => {
    const crate = d.fields.graphs?.[0]?.Krate ?? d.fields.graphs?.[0]
    const name = crate?.name ? `${crate.name} ${crate.version}` : d.fields.labels?.[0]?.span ?? ''
    return { rule: d.fields.advisory?.id ?? d.fields.code ?? 'deny', where: name, detail: d.fields.message, level: d.fields.severity }
  }),
  gitleaks: text => (JSON.parse(text || '[]') ?? []).map(f => ({ rule: f.RuleID, where: `${slash(f.File)}${f.Commit ? `@${f.Commit.slice(0, 9)}` : ''}`, detail: f.Description, level: 'error' })),
  zizmor: text => JSON.parse(text || '[]').map(f => {
    const at = f.locations.find(l => l.symbolic.kind === 'Primary') ?? f.locations[0]
    const path = at.symbolic.key.Local?.verbatim_path ?? at.symbolic.key.Local?.given_path
    if (!path) throw Error('zizmor changed how it names files')
    const route = (at.symbolic.route?.route ?? at.symbolic.route?.components ?? []).map(r => r.Key ?? r.Index ?? '').join('.')
    return { rule: f.ident, where: `${slash(path).replace(/^.*?\.github\//, '.github/')}:${route}`, detail: f.desc, level: f.determinations.severity === 'High' ? 'error' : 'warning' }
  }),
  ui: text => { const r = JSON.parse(text)
    return [...r.failures.map(f => ({ rule: f.check, where: f.where, detail: f.detail, level: 'error' })),
      ...r.accessibility.map(v => ({ rule: `a11y-${v.id}`, where: `${v.pages.join(',')} (${v.nodes})`, detail: `${v.help} ${v.examples[0]}`, level: ['serious', 'critical'].includes(v.impact) ? 'error' : 'warning' }))] },
}

export const checks = {
  secrets: { about: 'Keys and passwords in every commit of this branch', async run() {
    const report = join(out, 'gitleaks.json'), exe = await tool('gitleaks')
    // --redact keeps a found secret out of the report and the terminal.
    run(exe, ['git', repo, '--redact', '--no-banner', '--report-format', 'json', '--report-path', report], { ok: [0, 1] })
    return parse.gitleaks(readFileSync(report, 'utf8'))
  } },
  deps: { about: 'Advisories, licences, sources and withdrawn versions of every Rust dependency', async run() {
    const exe = await tool('cargo-deny'), found = []
    for (const manifest of ['Cargo.toml', 'launcher/src-tauri/Cargo.toml']) {
      const done = run(exe, ['--format', 'json', '--config', join(repo, 'deny.toml'), '--manifest-path', manifest, '--locked', 'check'], { ok: Array.from({ length: 16 }, (_, bits) => bits) })
      if (!/"type":\s*"summary"/.test(done.stderr + done.stdout)) throw Error(`cargo-deny gave no summary: ${done.stderr.slice(-400)}`)
      const parsed = parse.deny(done.stderr + '\n' + done.stdout)
      found.push(...parsed.map(f => ({ ...f, where: `${manifest.startsWith('launcher') ? 'launcher' : 'engine'}: ${f.where}` })))
    }
    return found
  } },
  workflows: { about: 'Unsafe patterns in the GitHub Actions workflows', async run() {
    const done = run(await tool('zizmor'), ['--offline', '--format', 'json', '--no-exit-codes', '.github'])
    return parse.zizmor(done.stdout)
  } },
  ui: { about: 'The real interface in a browser: pages, sizes, languages, keyboard, accessibility', needs: 'ui', async run() {
    const dist = join(out, 'interface')
    run(process.execPath, [join(repo, 'launcher', 'node_modules', 'typescript', 'bin', 'tsc'), '--noEmit'], { cwd: join(repo, 'launcher') })
    run(process.execPath, [join(repo, 'launcher', 'node_modules', 'vite', 'bin', 'vite.js'), 'build', '--logLevel', 'error', '--emptyOutDir', '--outDir', dist], { cwd: join(repo, 'launcher') })
    run(process.execPath, [join(ui, 'ui.mjs'), '--dist', dist, '--out', join(out, 'ui')])
    return parse.ui(readFileSync(join(out, 'ui', 'report.json'), 'utf8'))
  } },
}

export const key = (check, f) => `${check} | ${f.rule} | ${f.where}`

/** What is new, what was known and what the baseline lists that is gone. */
export function compare(found, baseline) {
  const known = new Set(baseline), now = new Set(found.map(f => f.key))
  return { fresh: found.filter(f => !known.has(f.key)), known: found.filter(f => known.has(f.key)), gone: baseline.filter(k => !now.has(k)) }
}

/** The accepted findings after a run: gone ones leave, kept ones keep their reason, new ones have none yet. */
export const accept = (found, before = {}) => Object.fromEntries([...new Set(found.map(f => f.key))].sort().map(k => [k, before[k] ?? '']))
export const unexplained = (accepted = {}) => Object.keys(accepted).filter(k => !accepted[k].trim())

async function main() {
  const { values: opt } = parseArgs({ options: { only: { type: 'string' }, accept: { type: 'boolean' }, list: { type: 'boolean' } } })
  if (opt.list) { for (const [name, c] of Object.entries(checks)) console.log(name.padEnd(10), c.about); return 0 }
  const names = opt.only ? opt.only.split(',') : Object.keys(checks)
  for (const name of names) if (!checks[name]) throw Error(`Unknown check ${name}. Use --list.`)
  mkdirSync(out, { recursive: true })
  const lock = join(out, 'running')
  if (existsSync(lock)) {
    try { process.kill(Number(readFileSync(lock, 'utf8')), 0); throw Error('Another quality run is in progress.') } catch (e) { if (e.code !== 'ESRCH') throw e }
  }
  writeFileSync(lock, String(process.pid))
  try {
    const file = join(repo, 'scripts', 'quality', 'baseline.json')
    const baseline = existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')) : {}
    if (names.some(n => checks[n].needs === 'ui') && !existsSync(join(ui, 'node_modules'))) pnpm(['install', '--frozen-lockfile', '--ignore-workspace'], { cwd: ui })
    const results = [], broken = [], unsaid = []
    for (const name of names) {
      const started = performance.now()
      try {
        const found = (await checks[name].run()).map(f => ({ ...f, key: key(name, f) }))
        const c = compare(found, Object.keys(baseline[name] ?? {}))
        results.push({ check: name, seconds: +((performance.now() - started) / 1000).toFixed(1), found: found.length, new: c.fresh, gone: c.gone, findings: found })
        console.log(`${name.padEnd(10)} ${found.length} found, ${c.fresh.length} new, ${c.gone.length} gone, ${results.at(-1).seconds} s`)
        for (const f of c.fresh) console.log(`  ${f.level} ${f.rule} | ${f.where} | ${String(f.detail).slice(0, 200)}`)
        if (opt.accept) baseline[name] = accept(found, baseline[name])
        for (const f of unexplained(baseline[name])) { unsaid.push(f); console.log(`  no reason written for ${f}`) }
      } catch (error) { broken.push(name); console.error(`${name.padEnd(10)} COULD NOT RUN: ${error.message}`) }
    }
    if (opt.accept) writeFileSync(file, JSON.stringify(baseline, null, 2) + '\n')
    const revision = run('git', ['rev-parse', 'HEAD']).stdout.trim()
    const report = { when: new Date().toISOString(), revision, dirty: !!run('git', ['status', '--porcelain']).stdout.trim(), broken, results }
    writeFileSync(join(out, 'report.json'), JSON.stringify(report, null, 2))
    appendFileSync(join(out, 'history.jsonl'), JSON.stringify({ ...report, results: results.map(({ check, seconds, found, new: fresh, gone }) => ({ check, seconds, found, new: fresh.length, gone: gone.length })) }) + '\n')
    console.log(`Report: ${slash(relative(repo, join(out, 'report.json')))}`)
    // A check that could not run is a failure, never a pass.
    return broken.length || unsaid.length || (!opt.accept && results.some(r => r.new.length)) ? 1 : 0
  } finally { rmSync(lock, { force: true }) }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) process.exitCode = await main()
