// A second reader that runs on this PC. It answers questions about files. It never edits any.
//   node scripts/assist/local.mjs status
//   node scripts/assist/local.mjs ask "question" [--file path]... [--diff revision] [--tokens 1200] [--keep]
//   node scripts/assist/local.mjs stop
// Good at finding what a file says, poor at judging code: see the measured accuracy in
// docs/orion/ecosistema. The answer is a lead to check, never evidence. It starts the server when
// it is asked, closes it after the answer (--keep leaves it for the next question) and refuses while the game, a measurement or another question is running: they need the card.
import { execFileSync, spawn } from 'node:child_process'
import { existsSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import { basename, isAbsolute, join, relative, resolve } from 'node:path'
import { parseArgs } from 'node:util'
import { fileURLToPath } from 'node:url'

const repo = realpathSync(fileURLToPath(new URL('../../', import.meta.url)))
const base = 'http://127.0.0.1:10100/inference/v1'
const lock = join(tmpdir(), 'orion-local-assist.lock'), server = join(tmpdir(), 'orion-local-assist.server')
// Characters. The model keeps its context on the card, so a longer text would push it out.
export const LIMIT = 48_000
const BUSY = ['orion.exe', 'larp.exe', 'vodka.exe', 'presentmon.exe']
const SECRET = /(^|[\\/])(\.env[^\\/]*|AGENTS\.local\.md|.*\.(pem|key|pfx|p12)|credentials[^\\/]*|settings\.local\.json)$/i

/** The process that forbids starting now, from the lines of `tasklist /fo csv /nh`. */
export function busyWith(tasks) {
  const names = tasks.split(/\r?\n/).map(line => line.split('","')[0].replace(/^"/, '').toLowerCase())
  return BUSY.find(name => names.includes(name)) ?? names.find(name => /^presentmon/.test(name))
}

/** The path inside the project, or an error for a file that is outside or private. */
export function readable(path, root = repo) {
  const full = realpathSync(resolve(root, path)), inside = relative(root, full)
  if (inside.startsWith('..') || isAbsolute(inside)) throw Error(`Outside the project: ${path}`)
  if (SECRET.test(inside)) throw Error(`Private file: ${path}`)
  return inside.replaceAll('\\', '/')
}

export function question(text, parts) {
  const body = parts.map(([name, content]) => `--- ${name}\n${content}\n--- end of ${name}`).join('\n\n')
  const whole = body ? `${body}\n\n${text}` : text
  if (whole.length > LIMIT) throw Error(`${whole.length} characters. The limit is ${LIMIT}: ask about fewer files.`)
  return whole
}

const running = () => {
  const taken = process.env.ORION_MEASURING_LOCK
  if (taken && existsSync(taken)) return 'a measurement'
  return process.platform === 'win32' ? busyWith(execFileSync('tasklist', ['/fo', 'csv', '/nh'], { encoding: 'utf8' })) : undefined
}
const get = async path => (await fetch(base + path, { signal: AbortSignal.timeout(4000) })).json()
const up = () => get('/models').then(r => r.data, () => null)

function command() {
  const path = process.env.ORION_MAGNITUDE ?? join(process.env.LOCALAPPDATA ?? homedir(), 'Programs', 'Magnitude CLI', 'magnitude.exe')
  if (!existsSync(path)) throw Error('Magnitude is not installed. Set ORION_MAGNITUDE to its launcher. See docs/development/agents.md.')
  return path
}

async function start() {
  const before = await up()
  if (before) return before
  const child = spawn(command(), ['serve'], { detached: true, stdio: 'ignore', windowsHide: true })
  child.unref()
  writeFileSync(server, String(child.pid))
  for (const end = Date.now() + 40_000; Date.now() < end;) {
    await new Promise(done => setTimeout(done, 500))
    const models = await up()
    if (models?.length) return models
  }
  throw Error('The local server gave no model in 40 s. Pull one first.')
}

/** Closes only the server this script started. One that a person opened loses its model and stays. */
async function stop() {
  if (await up()) execFileSync(command(), ['models', 'stop'], { stdio: 'ignore' })
  if (!existsSync(server)) return
  const pid = readFileSync(server, 'utf8')
  rmSync(server)
  if (process.platform !== 'win32') { try { process.kill(-Number(pid)) } catch { /* already gone */ } return }
  // The number may belong to another program by now.
  const owner = execFileSync('tasklist', ['/fi', `PID eq ${Number(pid)}`, '/fo', 'csv', '/nh'], { encoding: 'utf8' })
  if (owner.toLowerCase().includes(basename(command()).toLowerCase())) execFileSync('taskkill', ['/pid', String(Number(pid)), '/t', '/f'], { stdio: 'ignore' })
}

async function ask(text, opt) {
  const parts = (opt.file ?? []).map(path => { const name = readable(path); return [name, readFileSync(join(repo, name), 'utf8')] })
  if (opt.diff) {
    if (!/^[\w./~^-]+$/.test(opt.diff) || opt.diff.startsWith('-')) throw Error('Not a revision')
    parts.push([`diff ${opt.diff}`, execFileSync('git', ['diff', opt.diff, '--', '.', ':!*.lock', ':!*pnpm-lock.yaml'], { cwd: repo, encoding: 'utf8', maxBuffer: 1 << 26 })])
  }
  const content = question(text, parts), busy = running()
  if (busy) throw Error(`Not now: ${busy} is running and needs the card.`)
  if (existsSync(lock)) {
    try { process.kill(Number(readFileSync(lock, 'utf8')), 0) } catch (e) { if (e.code === 'ESRCH') rmSync(lock); else throw e }
  }
  writeFileSync(lock, String(process.pid), { flag: 'wx' })
  try {
    const models = await start(), model = process.env.ORION_LOCAL_MODEL ?? models[0].id
    if (!process.env.ORION_LOCAL_MODEL && models.length > 1) throw Error(`More than one model is here. Set ORION_LOCAL_MODEL to one of: ${models.map(m => m.id).join(', ')}`)
    const response = await fetch(base + '/chat/completions', { method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ model, temperature: 0, max_tokens: Number(opt.tokens), reasoning_effort: 'none',
        messages: [{ role: 'user', content }] }) })
    if (!response.ok) throw Error(`The local server answered ${response.status}: ${(await response.text()).slice(0, 300)}`)
    const { choices: [choice], usage } = await response.json()
    console.log(choice.message.content?.trim() || '(no answer)')
    console.error(`\n${model}, ${usage?.prompt_tokens} in, ${usage?.completion_tokens} out${choice.finish_reason === 'length' ? ', CUT SHORT' : ''}. A lead to check, not evidence.`)
  } finally {
    if (!opt.keep) await stop()
    rmSync(lock, { force: true })
  }
}

async function main() {
  const { values: opt, positionals: [verb, text] } = parseArgs({ allowPositionals: true,
    options: { file: { type: 'string', multiple: true }, diff: { type: 'string' }, keep: { type: 'boolean' }, tokens: { type: 'string', default: '1200' } } })
  if (verb === 'ask' && text) return ask(text, opt)
  if (verb === 'stop') return stop()
  if (verb === 'status') return console.log(JSON.stringify({ models: (await up())?.map(m => m.id) ?? null, busyWith: running() ?? null }))
  throw Error('Use: status, ask "question" [--file path] [--diff revision], stop')
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) await main().catch(e => { console.error(e.message); process.exitCode = 1 })
