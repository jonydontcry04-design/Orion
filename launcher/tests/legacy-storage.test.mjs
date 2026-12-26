import assert from 'node:assert/strict'
import test from 'node:test'
import { Script } from 'node:vm'
import ts from 'typescript'
import { launcherScript, modules } from './launcher-source.mjs'

const file = modules.find(module => module.fileName === 'legacy-storage.ts')
const source = file.statements.filter(node => ts.isFunctionDeclaration(node))
const script = new Script(launcherScript(source.map(node => node.getText().replace(/^export /, '')).join('\n')), { filename: 'launcher:legacy-storage' })

function storage(entries) {
  const values = new Map(entries)
  return {
    values,
    get length() { return values.size },
    key: index => [...values.keys()][index] ?? null,
    getItem: name => values.get(name) ?? null,
    setItem: (name, value) => values.set(name, value),
  }
}

test('preferences saved under the old name are copied to the new name once', () => {
  const app = {}
  script.runInNewContext(app)
  const store = storage([
    ['vodka.uiScale', '1.15'], ['vodka-data-folders', '["a"]'], ['vodka.updateLater', '0.9.1'],
    ['orion.updateLater', '0.9.2'], ['unrelated', 'x'], ['vodkaish', 'y'],
  ])
  assert.equal(app.adoptLegacyStorage(store), 2)
  assert.equal(store.values.get('orion.uiScale'), '1.15')
  assert.equal(store.values.get('orion-data-folders'), '["a"]')
  assert.equal(store.values.get('orion.updateLater'), '0.9.2', 'a newer choice is never overwritten')
  assert.equal(store.values.get('vodka.uiScale'), '1.15', 'the old entry stays for an older launcher')
  assert.ok(!store.values.has('orionish'))
  assert.equal(app.adoptLegacyStorage(store), 0)
})
