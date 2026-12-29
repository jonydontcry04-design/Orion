import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

const source = readFileSync(new URL('../src/live.ts', import.meta.url), 'utf8')
const art = readFileSync(new URL('../src/art.ts', import.meta.url), 'utf8')
const body = name => source.match(new RegExp(`export function ${name}\\([^]*?\\n}`))[0]
  .replace('export ', '').replace(/: (number \| null|Level)/g, '')
const { memoryLevel, share } = new Function(`${body('memoryLevel')}\n${body('share')}\nreturn { memoryLevel, share }`)()

test('memory warns from 85 % and is critical from 95 %, and a missing figure is no figure', () => {
  assert.equal(memoryLevel(84.9), 'calm')
  assert.equal(memoryLevel(85), 'warning')
  assert.equal(memoryLevel(94.9), 'warning')
  assert.equal(memoryLevel(95), 'critical')
  assert.equal(memoryLevel(null), 'none')
  assert.equal(share(null, 8), null)
  assert.equal(share(4, null), null)
  assert.equal(share(4, 0), null)
  assert.equal(share(4, 8), 50)
  assert.equal(share(9, 8), 100)
})

test('the icon strip has a name for each of its 36 cells', () => {
  const names = art.match(/const names = \[([^]*?)\]/)[1].match(/'[^']+'/g)
  assert.equal(names.length, 36)
  assert.equal(new Set(names).size, 36)
})
