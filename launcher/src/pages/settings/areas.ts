// The five tabs of Settings. Each one opens existing sections: no setting moves.
// Performance has no section of its own. It gathers the settings that change frame
// rate, input delay and memory from Graphics, Display and Advanced, where they stay.

export type SettingsArea = 'general' | 'graphics' | 'performance' | 'controls' | 'advanced'

export const settingsAreas: { id: SettingsArea; label: string; sections: string[] }[] = [
  { id: 'general', label: 'General', sections: ['game', 'launcher'] },
  { id: 'graphics', label: 'Graphics', sections: ['graphics', 'display'] },
  { id: 'performance', label: 'Performance', sections: [] },
  { id: 'controls', label: 'Controls', sections: ['controls'] },
  { id: 'advanced', label: 'Advanced', sections: ['advanced'] },
]

const subviews: Record<string, string> = { keybinds: 'controls', buttons: 'controls', experimental: 'advanced', version: 'launcher' }

/** The tab a section belongs to, through its parent for a subview. */
export function areaOfSection(section: string): SettingsArea {
  const home = subviews[section] ?? section
  return settingsAreas.find(area => area.sections.includes(home))?.id ?? 'general'
}

/** Every place Q and E stop at, in the order of the tabs: each section, and Performance. */
export const settingsStops: readonly string[] = settingsAreas.flatMap(area => area.sections.length ? area.sections : [area.id])

/** The stop before or after the one shown. A subview counts as its parent section. */
export function nextSettingsStop(section: string, view: string, step: number): string {
  const current = view === 'performance' ? 'performance' : subviews[section] ?? section
  const at = Math.max(0, settingsStops.indexOf(current))
  return settingsStops[(at + step + settingsStops.length) % settingsStops.length]
}

export const performanceKeys: ReadonlySet<string> = new Set([
  'preset', 'console',
  'upscaler', 'upscaler_mode',
  'frame_generation', 'frame_generator', 'useMfgUnlocker',
  'reflex', 'frame_warp',
  'vsync', 'frame_rate', 'frame_pacing', 'perf_overlay', 'perf_alerts',
  'tune_to_pc', 'asyncCompute', 'subrenderWorkers', 'prepareMode', 'lazyPipelines',
  'cardBudget', 'streamBudget', 'keptMipsMb', 'mipBias', 'dstorageCacheGb',
  'allowTearing', 'sync_interval',
])
