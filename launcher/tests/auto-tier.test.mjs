import assert from 'node:assert/strict'
import test from 'node:test'
import { chooseTier, measured } from '../src/auto-tier.ts'

const tier = (id, mode, draw) => ({ id, settings: {
  upscaler: 'fsr', upscaler_mode: mode, draw_scale: draw, texture_detail: 'full', frame_generation: '2x', frame_generator: 'fsr' } })
const tiers = [tier('max-fps', 'performance', '50%'), tier('performance', 'balanced', '70%'),
  tier('balanced', 'quality', '80%'), tier('quality', 'quality', '100%')]
const card = (gb, width = 1920, height = 1080) => ({ gpu: 'AMD Radeon RX 7600', vramBytes: gb * 2 ** 30, displayWidth: width, displayHeight: height })
const run = (id, p99, over = {}) => ({ status: 'complete', warmup: false, adapter: 'AMD Radeon RX 7600',
  summary: { fps_mean: 40, frametime_p95_ms: p99, frametime_p99_ms: p99 },
  settings: { ...tiers.find(item => item.id === id).settings, frame_generation: 'off', frame_rate: 'default' }, ...over })
const twice = (id, p99, over) => [run(id, p99, over), run(id, p99, over)]
const choose = (hw, runs = [], fits = () => true) => chooseTier(tiers, hw, runs, fits)

test('without benchmarks the choice rests on memory, the display and what fits', () => {
  assert.deepEqual([6, 8, 12, 16].map(gb => choose(card(gb)).id), ['max-fps', 'performance', 'balanced', 'quality'])
  assert.equal(choose(card(16, 3840, 2160)).id, 'balanced')
  assert.deepEqual(choose(card(16), [], ({ id }) => id === 'max-fps'), { id: 'max-fps', basis: 'memory' })
  for (const hw of [undefined, { gpu: null, vramBytes: null }]) assert.deepEqual(choose(hw), { id: 'balanced', basis: 'unknown' })
})

test('benchmarks of this card raise or lower the choice', () => {
  assert.deepEqual(choose(card(8), twice('balanced', 30)), { id: 'balanced', basis: 'held' })
  assert.deepEqual(choose(card(8), twice('performance', 45)), { id: 'max-fps', basis: 'fell', fell: 'performance' })
  assert.deepEqual(choose(card(8), [...twice('performance', 30), ...twice('balanced', 40)]), { id: 'performance', basis: 'held' })
  // Even the lightest fell: there is nothing below it.
  assert.deepEqual(choose(card(6), twice('max-fps', 50)), { id: 'max-fps', basis: 'fell', fell: 'max-fps' })
  // A lighter preset that held says nothing against the heavier one not tried.
  assert.deepEqual(choose(card(12), twice('max-fps', 20)), { id: 'balanced', basis: 'memory' })
  // Memory still rules out a preset that ran well once.
  assert.equal(choose(card(8), twice('quality', 20), ({ id }) => id !== 'quality').id, 'performance')
})

test('runs that prove nothing are left out', () => {
  const hw = card(8)
  const bad = { warmup: { warmup: true }, card: { adapter: 'Other card' }, status: { status: 'contaminated' }, none: { summary: null } }
  for (const [name, over] of Object.entries(bad)) assert.equal(measured(twice('balanced', 20, over), tiers[2], hw), undefined, name)
  assert.equal(measured([run('balanced', 20)], tiers[2], hw), undefined, 'one run is not enough')
  const capped = twice('balanced', 34).map(item => ({ ...item, settings: { ...item.settings, frame_rate: '30' } }))
  assert.equal(measured(capped, tiers[2], hw), undefined, 'a 30 FPS limit is not a slow card')
  const old = twice('balanced', 20).map(({ settings: { draw_scale, ...settings }, ...item }) => ({ ...item, settings }))
  assert.equal(measured(old, tiers[2], hw), undefined, 'a run that does not say its draw distance')
  assert.equal(measured(twice('quality', 20), tiers[2], hw), undefined, 'another preset')
})
