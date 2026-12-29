import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { launcherScript, statements } from './launcher-source.mjs'
import { LAUNCHER_LANGUAGES, setLanguage, t } from '../src/i18n.ts'

registerHooks({
  resolve(specifier, context, next) {
    return next(specifier.startsWith('.') && !specifier.endsWith('.ts') ? specifier + '.ts' : specifier, context)
  },
})
const { backendText } = await import('../src/backend-text.ts')
const { esc } = await import('../src/ui.ts')
const languages = LAUNCHER_LANGUAGES.map(([code]) => code).filter(code => !['en', 'auto'].includes(code))
globalThis.document = { documentElement: {} }

function fixture(runner) {
  const names = ['renderRunnerSetup', 'runnerPath', 'selectField', 'requiredSetupFailure', 'updateMenu']
  const functions = statements.filter(n => ts.isFunctionDeclaration(n) && names.includes(n.name.text))
  assert.equal(functions.length, names.length)
  const linux = { runner, crossover: '', bottle: 'Orion', wine: '', winePrefix: '', gameFile: '', pins: {} }
  const s = {
    t, esc, tx: (...args) => esc(t(...args)), icons: {}, setupChecks: [], runnerBlocked: () => false, formatChoiceLabel: String,
    runnerLabels: { wine: 'Wine executable', winePrefix: 'Wine prefix', crossover: 'CrossOver application', bottle: 'CrossOver bottle' },
    config: { linux },
    boot: { appVersion: '1', config: { linux }, platform: {
      runnerChoices: ['crossover', 'wine'], actions: ['checkSetup', 'installCompiler'], requiredChecks: ['setup'],
      prefixes: ['/p', '/p'], updateMode: 'manual', archive: 'Orion-macos-arm64.dmg',
    } },
  }
  runInNewContext(launcherScript(functions.map(n => n.getText().replace(/^export /, '')).join('\n')), s)
  return s
}

test('macOS offers its own runners, says playing is experimental and hides Proton and FSR', async () => {
  await setLanguage('es', null)
  const crossover = fixture('crossover').renderRunnerSetup()
  assert.match(crossover, /Configuración de macOS/)
  assert.match(crossover, /es experimental/)
  assert.match(crossover, /id="runner-crossover"[^]*id="runner-bottle"/)
  assert.doesNotMatch(crossover, /data-runner-action="bottle"/)
  const wine = fixture('wine').renderRunnerSetup()
  assert.match(wine, /id="runner-wine"[^]*id="runner-winePrefix"/)
  for (const html of [crossover, wine]) assert.doesNotMatch(html, /proton|runner-fsr|Linux/i)
  assert.match(fixture('wine').updateMenu(), /Aplicaciones/)
  await setLanguage('en', null)
})

test('every reason a Mac cannot play is translated', async () => {
  const read = name => readFileSync(new URL('../src-tauri/src/platform/macos/' + name + '.rs', import.meta.url), 'utf8')
  const messages = [
    ...[...read('facts').matchAll(/"((?:The game (?:cannot|needs)|Rosetta is)[^"]+)"/g)].map(m => m[1]),
    ...[...read('runner').split('#[cfg(test)]')[0].matchAll(/"((?:CrossOver|Write the|This (?:Wine|runner)|D3DMetal|The Microsoft|Select the) [^"]+)"/g)].map(m => m[1]),
    ...[...read('paths').matchAll(/"((?:This package|The engine folder|Write the|Select the) [^"]+)"/g)].map(m => m[1]),
    ...[...read('checks').matchAll(/"(\{[^"]+\.)"/g)].map(m => m[1]),
    /UNPROVEN: &str = "([^"]+)"/.exec(read('mod'))[1],
    'macOS runner terminated by signal 9', 'macOS runner exited (exit status: 1). Check the launcher log.',
  ].map(text => text.replace('{version}', '3.0').replace('{card}', 'Apple M3').replaceAll('{}', '16'))
  assert.ok(messages.length >= 19, String(messages.length))
  for (const code of languages) {
    await setLanguage(code, null)
    for (const message of messages) assert.notEqual(backendText(message), message, code + ': ' + message)
  }
  await setLanguage('en', null)
})
