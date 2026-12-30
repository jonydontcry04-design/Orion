import type { BenchmarkRun } from './api/benchmark'
import type { Hardware, Values } from './types'

/** From the lightest preset to the heaviest. */
export type Tier = { id: string; settings: Values }

export type AutoChoice = {
  id: string
  /** What decided: this PC's own benchmarks, its video memory, or nothing known of the card. */
  basis: 'held' | 'fell' | 'memory' | 'unknown'
  /** The preset whose benchmark fell below the floor. */
  fell?: string
}

// One frame in a hundred may take longer than 30 FPS allows, no more.
const FLOOR_MS = 1000 / 30
const MIN_RUNS = 2
// The benchmark turns frame generation off, so it says nothing of these.
const ignored = ['frame_generation', 'frame_generator']

function sameCard(run: BenchmarkRun, hw: Hardware): boolean {
  return !!run.adapter && !!hw.gpu && run.adapter.trim().toLowerCase() === hw.gpu.trim().toLowerCase()
}

/** A run says something of a preset only if it names that preset's upscaling and textures and contradicts nothing. */
function ranWith(run: BenchmarkRun, tier: Tier): boolean {
  const named = Object.entries(tier.settings).filter(([key]) => !ignored.includes(key))
  return ['upscaler', 'upscaler_mode', 'draw_scale'].every(key => run.settings[key] !== undefined) &&
    named.every(([key, value]) => run.settings[key] === undefined || run.settings[key] === value)
}

/** `true` held the floor, `false` fell below it, `undefined` not measured enough. */
export function measured(runs: BenchmarkRun[], tier: Tier, hw: Hardware): boolean | undefined {
  const times = runs
    .filter(run => run.status === 'complete' && !run.warmup && !['20', '30'].includes(run.settings.frame_rate) && run.summary && sameCard(run, hw) && ranWith(run, tier))
    .map(run => run.summary!.frametime_p99_ms)
    .filter(ms => Number.isFinite(ms) && ms > 0)
    .sort((a, b) => a - b)
  if (times.length < MIN_RUNS) return undefined
  const middle = times.length >> 1
  const median = times.length % 2 ? times[middle] : (times[middle - 1] + times[middle]) / 2
  return median <= FLOOR_MS
}

/** A start, not a measurement: how much memory the card has for the picture asked of it. */
function estimate(tiers: Tier[], hw: Hardware, fits: (tier: Tier) => boolean): number {
  const gb = (hw.vramBytes ?? 0) / 2 ** 30
  let at = gb < 7 ? 0 : gb < 11 ? 1 : gb < 15 ? 2 : 3
  // Above 1440p the same card has more than twice the pixels to fill.
  if ((hw.displayWidth ?? 0) * (hw.displayHeight ?? 0) > 2560 * 1600) at--
  at = Math.max(0, Math.min(at, tiers.length - 1))
  while (at > 0 && !fits(tiers[at])) at--
  return at
}

export function chooseTier(tiers: Tier[], hw: Hardware | undefined, runs: BenchmarkRun[], fits: (tier: Tier) => boolean): AutoChoice {
  if (!hw?.vramBytes) return { id: (tiers.find(tier => tier.id === 'balanced') ?? tiers[0]).id, basis: 'unknown' }
  const results = tiers.map(tier => measured(runs, tier, hw))
  const start = estimate(tiers, hw, fits)
  // A heavier preset cannot do better than one that fell.
  const fell = results.indexOf(false)
  const top = fell < 0 ? tiers.length - 1 : Math.max(0, fell - 1)
  const held = results.lastIndexOf(true, top)
  if (held >= 0 && held >= Math.min(start, top) && fits(tiers[held])) return { id: tiers[held].id, basis: 'held' }
  if (start > top || (fell === 0 && start === 0)) return { id: tiers[top].id, basis: 'fell', fell: tiers[fell].id }
  return { id: tiers[start].id, basis: 'memory' }
}
