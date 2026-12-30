import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { repo, tool, tools } from '../quality/get-tools.mjs'
import { accept, compare, parse, unexplained } from '../quality/run.mjs'
import { definitions, launchDefaults } from '../quality/ui/mock.mjs'

test('every tool is pinned to one https file and its SHA-256', () => {
  for (const [name, pin] of Object.entries(tools)) {
    assert.match(pin.sha256, /^[0-9a-f]{64}$/, name)
    assert.ok(pin.url.startsWith('https://github.com/') && pin.url.includes(pin.version), name)
  }
})

test('a download that is not the recorded file leaves nothing behind', async () => {
  const root = mkdtempSync(join(tmpdir(), 'orion-quality-'))
  try {
    const wrong = async () => ({ ok: true, arrayBuffer: async () => new TextEncoder().encode('not the tool').buffer })
    await assert.rejects(tool('zizmor', root, wrong), /not the recorded file/)
    assert.deepEqual(readdirSync(root), [])
  } finally { rmSync(root, { recursive: true, force: true }) }
})

test('only a finding outside the baseline is new, and a fixed one is named', () => {
  const { fresh, known, gone } = compare([{ key: 'a' }, { key: 'c' }], ['a', 'b'])
  assert.deepEqual([fresh.map(f => f.key), known.map(f => f.key), gone], [['c'], ['a'], ['b']])
})

test('a leaked key is reported by place and rule, never by its value', () => {
  const [found] = parse.gitleaks(JSON.stringify([{ RuleID: 'generic-api-key', File: 'a\\b.ts', Commit: '0123456789abcdef', Description: 'Key', Secret: 'TOPSECRET', Match: 'k=TOPSECRET' }]))
  assert.equal(found.where, 'a/b.ts@012345678')
  assert.ok(!JSON.stringify(found).includes('TOPSECRET'))
})

test('the simulated launcher reads the real settings and launch defaults', () => {
  assert.ok(definitions(repo).every(d => d.key && d.choices.length))
  assert.equal(typeof launchDefaults(repo).vsync, 'boolean')
})

test('a workflow finding names its file, and an unknown format is not a pass', () => {
  const finding = key => JSON.stringify([{ ident: 'unpinned-uses', desc: 'x', determinations: { severity: 'High' }, locations: [{ symbolic: { kind: 'Primary', key, route: { route: [{ Key: 'jobs' }, { Index: 0 }] } } }] }])
  assert.equal(parse.zizmor(finding({ Local: { verbatim_path: '.github\\workflows\\a.yml' } }))[0].where, '.github/workflows/a.yml:jobs.0')
  assert.throws(() => parse.zizmor(finding({ New: {} })))
})

test('accepting keeps the written reasons, drops what is gone and leaves new ones to be explained', () => {
  const next = accept([{ key: 'kept' }, { key: 'new' }], { kept: 'because', gone: 'because' })
  assert.deepEqual(next, { kept: 'because', new: '' })
  assert.deepEqual(unexplained(next), ['new'])
})

test('every accepted finding in the project says why it stays', () => {
  const baseline = JSON.parse(readFileSync(new URL('../quality/baseline.json', import.meta.url), 'utf8'))
  for (const [check, accepted] of Object.entries(baseline)) assert.deepEqual(unexplained(accepted), [], check)
})
