import test from 'node:test'
import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { setLanguage } from '../src/i18n.ts'

// Resolve the extensionless imports that Vite normally handles.
registerHooks({
  resolve(specifier, context, next) {
    return next(specifier.startsWith('.') && !specifier.endsWith('.ts') ? specifier + '.ts' : specifier, context)
  },
})
const { networkLink, networkRows } = await import('../src/network-check.ts')

const times = (medianMs, jitterMs, lost = 0, sent = 50) => ({ sent, received: sent - lost, medianMs, worstMs: medianMs, jitterMs })
const report = {
  adapter: { medium: 'wifi', linkMbps: 866 },
  router: times(2.34, 0.46),
  internet: [{ name: 'Cloudflare', times: times(18.2, 12, 5) }],
  names: [{ name: 'own', times: times(0, 0, 7, 7) }, { name: 'Google', times: times(21, 1, 0, 7) }],
  findings: ['providerLoss', 'nameServerSilent'],
}

test('the connection check says what it found first, then the figures', () => {
  const rows = networkRows(report)
  assert.deepEqual(rows.map(row => row.tone), ['warn', 'warn', 'info', 'info', 'info', 'info'])
  assert.match(rows[0].title, /beyond the router/)
  assert.deepEqual(rows.slice(2).map(row => [row.title, row.detail]), [
    ['Router', '2.3 ms, varies 0.5 ms, 0 of 50 lost'],
    ['Internet (Cloudflare)', '18 ms, varies 12 ms, 5 of 50 lost'],
    ['Your DNS', 'No answer'],
    ['DNS of Google', '21 ms, varies 1.0 ms, 0 of 7 lost'],
  ])
  assert.equal(networkLink(report), 'Wi-Fi, 866 Mbps')
  assert.equal(networkLink({ ...report, adapter: null }), '')
})

test('the connection check reads in Spanish', async () => {
  globalThis.document = { documentElement: {} }
  try {
    await setLanguage('es', null)
    assert.equal(networkRows(report)[2].detail, '2.3 ms, varía 0.5 ms, 0 de 50 perdidos')
    assert.equal(networkRows({ ...report, findings: ['sound'] })[0].title, 'No se encontraron problemas en la conexión.')
  } finally {
    await setLanguage('en', null)
  }
})
