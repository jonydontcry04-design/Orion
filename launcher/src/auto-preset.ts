import { benchmarkHistory, type BenchmarkRun } from './api/benchmark'
import { chooseTier, type AutoChoice } from './auto-tier'
import { evaluateConfigFit } from './budget'
import { setNotice } from './feedback'
import { applyGraphicsPreset, graphicsPresets, rememberAuto } from './graphics-presets'
import { t } from './i18n'
import { compactGpuName } from './render'
import { state } from './state'

function explain(choice: AutoChoice): string {
  const label = (id: string) => t(graphicsPresets().find(item => item.id === id)!.label)
  const chosen = label(choice.id)
  switch (choice.basis) {
    case 'held': return t('Automatic chose {0}: it stayed above 30 FPS in your benchmarks.', chosen)
    case 'fell': return t('Automatic chose {0}: {1} fell below 30 FPS in your benchmarks.', chosen, label(choice.fell!))
    case 'memory': return t('Automatic chose {0} for the video memory of your {1}. A benchmark of a preset makes the choice more exact.',
      chosen, compactGpuName(state.hardware?.gpu))
    case 'unknown': return t('Automatic chose {0}. Your graphics card could not be read.', chosen)
  }
}

/** Selects the preset for this PC. Undo returns to the settings before it, as with any preset. */
export async function applyAutomatic(): Promise<void> {
  const ready = () => !state.hardwarePending && state.settingsLoaded && !state.editingProfile
  if (!ready()) return
  let runs: BenchmarkRun[] = []
  try {
    runs = (await benchmarkHistory(state.config.paths.cacheDir)).runs
  } catch {
    // Without its history the choice rests on the hardware.
  }
  if (!ready()) return
  const values = { ...state.values, ...state.pendingSettingWrites }
  const choice = chooseTier(graphicsPresets(), state.hardware ?? undefined, runs, ({ settings }) =>
    evaluateConfigFit(state.hardware ?? undefined, state.config, { ...values, ...settings }).verdict !== 'over')
  applyGraphicsPreset(choice.id)
  rememberAuto(choice.id)
  setNotice(explain(choice))
}
