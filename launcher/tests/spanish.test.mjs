import assert from 'node:assert/strict'
import test from 'node:test'
import { audit, rustLiterals } from '../../scripts/quality/spanish.mjs'

const found = await audit()
const { backendText } = await import('../src/backend-text.ts')
const { setLanguage, nativeMessages } = await import('../src/i18n.ts')

test('every text the launcher, its native side, the game panels and the installer show has Spanish', () => {
  for (const [part, list] of Object.entries(found)) {
    assert.deepEqual(list, [], `${part}: add the Spanish, see scripts/quality/spanish.mjs`)
  }
})

test('the audit reads Rust texts outside comments and tests', () => {
  const source = `// "comment"
fn a() { bail!("Could not \\
    open {}", 'x'); let r = r#"raw "text""#; }
#[cfg(test)]
mod tests { fn b() { bail!("only a test") } }
fn c() { let brace = "{"; format!("still seen") }`
  assert.deepEqual(rustLiterals(source).map(l => l.text), ['Could not open {}', 'raw "text"', '{', 'still seen'])
})

test('a chain of native errors is translated part by part and keeps what Windows said', async () => {
  await setLanguage('es', null)
  assert.equal(backendText('Reading C:\\a b\\launcher-config.json: Access is denied. (os error 5)'),
    'Al leer C:\\a b\\launcher-config.json: Access is denied. (os error 5)')
  assert.equal(backendText('Backing up SARC0001: Expected a regular file'), 'Al hacer una copia de SARC0001: Se esperaba un archivo normal')
  assert.equal(backendText('Installing the restored saves at D:\\x: disk full'), 'Al instalar las partidas restauradas en D:\\x: disk full')
  assert.equal(backendText('No launcher settings saved\n/home/x'.slice(-7)), '/home/x')
  assert.equal(backendText('some unknown words: and more. Nothing here'), 'some unknown words: and more. Nothing here')
  // A long message nobody knows must not hang the page.
  const long = 'x: y. '.repeat(400)
  const start = performance.now()
  assert.equal(backendText(long), long)
  assert.ok(performance.now() - start < 2000)
  await setLanguage('de', null)
  assert.deepEqual(nativeMessages(), {})
  assert.equal(backendText('Unknown setting'), 'Unknown setting')
})

test('the native catalogue keeps every value of the English text', async () => {
  await setLanguage('es', null)
  const values = text => (text.match(/\{\d\}/g) ?? []).sort().join()
  for (const [english, spanish] of Object.entries(nativeMessages())) {
    assert.equal(values(spanish), values(english), english)
    assert.ok(spanish.trim() && spanish !== english || /^Orion \{0\}/.test(english), english)
  }
})

// Names, units and words Spanish spells the same. A new text left in English is not in this list.
const SAME = new Set(`Router|Internet ({0})|Cable, {0} Mbps|Wi-Fi, {0} Mbps|Simple|HDR|Mouse|General|Beta|GPU|VRAM|PS5 Pro|CPU|Auto|Auto (PC)|Auto ({0})
Base|Boost|Mods|Plugins|Scripts|SDL|Orion|Vice|Leonida|Error|Experimental|Gamma|Hardware|LMB|MMB|RMB|LarpCity (AppData)|Launcher|Magenta|Natural|Panel|Pipelines
NVIDIA Reflex|Reflex Frame Warp|Reflex 2 Frame Warp|RTX Reflex 2 Frame Warp|RTX Ray Reconstruction|DLSS Frame Gen + Reflex|DLSS Quality + DLSS FG 2× + Reflex + MFG-Unlocker
Intel XeSS 3.0.2|Intel XeSS SR + FG|RivaTuner Statistics Server|Resizable BAR|Ultimate Edition|Vice City Pack|Ultra|VSync|Zinc|rcas|{0} nits|{0} GiB|{0} KiB|{0} MiB
DualSense|DualSense Edge|Options / Menu|Options|Bluetooth|USB|Radio|Path tracing`.split(/[|\n]/))

test('a text is the same in Spanish and English only where Spanish says it so', async () => {
  const { default: spanish } = await import('../src/locales/es.ts')
  const same = Object.entries(spanish).filter(([english, value]) => value === english && /[a-z]{3}/i.test(english) && !SAME.has(english))
  assert.deepEqual(same.map(([english]) => english), [])
})
