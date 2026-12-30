import assert from 'node:assert/strict'
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { busyWith, LIMIT, question, readable } from '../assist/local.mjs'

test('the game or a frame recorder keeps the local model from starting', () => {
  const line = name => `"${name}","123","Console","1","10 KB"`
  assert.equal(busyWith([line('explorer.exe'), line('Orion.exe')].join('\r\n')), 'orion.exe')
  assert.equal(busyWith(line('PresentMon-2.3.1-x64.exe')), 'presentmon-2.3.1-x64.exe')
  assert.equal(busyWith([line('explorer.exe'), line('orion-launcher.exe')].join('\r\n')), undefined)
})

test('only files of the project that are not private reach the model', () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), 'orion-assist-')))
  try {
    for (const name of ['a.rs', '.env', 'AGENTS.local.md', 'signing.pfx']) writeFileSync(join(root, name), '')
    assert.equal(readable('a.rs', root), 'a.rs')
    for (const name of ['.env', 'AGENTS.local.md', 'signing.pfx']) assert.throws(() => readable(name, root), /Private/)
    assert.throws(() => readable(process.execPath, root), /Outside/)
  } finally { rmSync(root, { recursive: true }) }
})

test('a question too long for the card is refused, not cut', () => {
  assert.match(question('Why?', [['a.rs', 'fn a() {}']]), /--- a\.rs\nfn a\(\) \{\}\n--- end of a\.rs\n\nWhy\?/)
  assert.throws(() => question('Why?', [['a.rs', 'x'.repeat(LIMIT)]]), /fewer files/)
})
