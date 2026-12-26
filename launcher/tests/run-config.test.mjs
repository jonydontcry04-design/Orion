import assert from 'node:assert/strict'
import test from 'node:test'
import { modules } from './launcher-source.mjs'

// "Play once without mods" is offered after a crash. This runs the expression
// the launcher itself uses to build that run's configuration.
const shell = modules.find(file => file.fileName === 'shell.ts').getFullText()
const source = shell.match(/const config = (withoutMods[\s\S]*?: state\.config)\r?\n/)?.[1]
const saved = () => ({ paths: { dataDir: 'D:/data' }, launch: { disableNativeMods: false, vsync: true }, profiles: {} })
const configForRun = (config, withoutMods) => new Function('state', 'withoutMods', 'return ' + source)({ config }, withoutMods)

test('playing once without mods turns them off for that run and leaves the saved choice alone', () => {
  assert.ok(source, 'the launcher builds the run configuration in one expression')
  const config = saved()
  const run = configForRun(config, true)
  assert.equal(run.launch.disableNativeMods, true)
  assert.equal(run.launch.vsync, true)
  assert.equal(run.paths, config.paths)
  // The saved configuration still loads mods on the next ordinary Play.
  assert.deepEqual(config, saved())
  assert.notEqual(run.launch, config.launch)
})

test('an ordinary run starts with the saved configuration unchanged', () => {
  const config = saved()
  assert.equal(configForRun(config, false), config)
})

test('only the crash card asks for a run without mods, and nothing writes the saved setting for it', () => {
  assert.equal(shell.match(/launchProcess\('play', false, true\)/g)?.length, 1)
  assert.doesNotMatch(shell, /launch\.disableNativeMods\s*=[^=]/)
  assert.match(shell, /invoke<void>\('start_process', \{ config, kind, changes: \{\} \}\)/)
})
