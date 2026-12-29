// A stand-in for the Tauri side, so the real interface can run in a browser with no launcher,
// no game folder and no personal settings. Every value is a fixture, never a measurement.
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

const GB = 2 ** 30

/** The real settings catalogue, read from the Rust source so the pages show every row. */
export function definitions(repo) {
  const src = readFileSync(join(repo, 'crates/larp-game/src/settings.rs'), 'utf8').replace(/^\s*\/\/.*$/gm, '')
  const lists = {}
  const options = text => {
    const numbers = text.match(/numbers!\[([^\]]*)\]/)
    if (numbers) return numbers[1].split(',').map(s => s.trim()).filter(Boolean)
    const named = [...text.matchAll(/\bc\("([^"]*)"/g)].map(m => m[1])
    if (named.length) return named
    for (const id of text.match(/\b[A-Z][A-Z_]{3,}\b/g) || []) if (lists[id]) return lists[id]
    return null
  }
  for (const m of src.matchAll(/const ([A-Z_]+): &\[Choice\]\s*=\s*([\s\S]*?\]);/g)) lists[m[1]] = options(m[2]) || []
  const body = src.slice(src.indexOf('pub const SETTINGS')).split(/#\[cfg\(test\)\]/)[0]
  const rows = []
  for (const block of body.split(/\n    (?=Setting \{|untested\()/).slice(1)) {
    const untested = block.startsWith('untested(')
    const text = [...block.matchAll(/"((?:[^"\\]|\\.)*)"/g)].map(m => m[1])
    const field = name => block.match(new RegExp(`\\b${name}:\\s*"((?:[^"\\\\]|\\\\.)*)"`))?.[1]
    const key = untested ? text[0] : field('key')
    const choices = options(untested ? block : block.slice(block.indexOf('choices:'), block.indexOf('when:')))
    if (!key || !choices) continue
    rows.push({ key, label: (untested ? text[1] : field('label')) || key, description: (untested ? text[2] : field('about')) || '',
      choices, defaultDetail: null, advanced: untested || /Page::Untested/.test(block), launchOnly: /When::Launch/.test(block), inProfiles: true })
  }
  if (rows.length < 40) throw Error(`Only ${rows.length} settings were read from settings.rs. The reader no longer fits the source.`)
  return rows
}

/** LaunchOptions::default(), read from config.rs. */
export function launchDefaults(repo) {
  const src = readFileSync(join(repo, 'launcher/src-tauri/src/config.rs'), 'utf8')
  const block = src.match(/impl Default for LaunchOptions \{[\s\S]*?\n\}/)[0], out = {}
  for (const [, name, value] of block.matchAll(/^\s{12}(\w+): (.+?),(?:\s*\/\/.*)?$/gm)) {
    out[name.replace(/_(\w)/g, (_, c) => c.toUpperCase())] = /^"/.test(value) ? value.match(/^"([^"]*)"/)[1]
      : value === 'true' ? true : value === 'false' ? false : /^\d+$/.test(value) ? +value
        : /String::new/.test(value) ? '' : /^DEFAULT\b/.test(value) ? 'default' : null
  }
  return { ...out, dsInput: 'auto', gameDisplay: 'last' }
}

export function responses(repo, language = 'en') {
  const launch = launchDefaults(repo)
  const version = JSON.parse(readFileSync(join(repo, 'launcher/package.json'), 'utf8')).version
  const root = 'X:\\Fixture'
  const paths = { gameDir: `${root}\\game`, larpExe: `${root}\\orion.exe`, dataDir: `${root}\\data`, cacheDir: `${root}\\cache`,
    bindings: `${root}\\bindings.ini`, shaderReplace: '', modsDir: `${root}\\mods` }
  const packages = ['fsr', 'dlss', 'agility'].map(id => ({ id, title: `Fixture ${id}`, detail: 'Simulated row', folder: id, status: id === 'fsr' ? 'Verified' : 'Missing', missing: [], mismatched: [] }))
  return {
    bootstrap: { appVersion: version, configPath: `${root}\\launcher-config.json`, defaultLaunch: launch, definitions: definitions(repo),
      notice: null, firstRun: false, startupStatus: null, systemLanguage: 'en', singleKeyActions: [], reports: false,
      config: { rainFixDefaultV090: true, rememberWindowState: true, paths, launch, activeProfile: 'Default',
        profiles: { Default: { launch, settings: {} } }, theme: { preset: 'ember', colors: {} }, language },
      platform: { updateMode: 'automatic', archive: '', profile: true, agility: true, shortcut: true, requiredChecks: [], actions: ['benchmark'],
        runtimeDir: null, core: 'orion.exe', shaderDir: null, dataDir: paths.dataDir, cacheDir: paths.cacheDir, logs: `${root}\\logs`,
        runnerChoices: [], defaultPins: {}, pickers: [], prefixes: null, importPath: null, keyHints: [], messages: [] } },
    hardware_info: { displayWidth: 1920, displayHeight: 1080, arch: 'rdna3', gpu: 'Fixture GPU', vendorId: 0x1002, vramBytes: 8 * GB,
      vramBudgetBytes: 7 * GB, ramBytes: 32 * GB, logicalCores: 16, os: 'Windows 11',
      cpu: { name: 'Fixture CPU', hybrid: false, x3d: false, logicalCores: 16 }, cpuAuto: { profile: null, values: { workers: 0, asyncCompute: true }, reason: '' }, cpuProfiles: [] },
    load_settings: {}, check_path: null, inspect_game_dir: null, check_setup: '', previous_releases: [], playtime_seconds: 0,
    live_usage: { cpu: 18, gpu: 42, ramUsed: 13.4 * 2 ** 30, ramTotal: 32 * 2 ** 30, vramUsed: 3.1 * 2 ** 30, vramTotal: 8 * 2 ** 30 },
    check_update: { currentVersion: version, latestVersion: version, updateAvailable: false, releaseName: version, releaseUrl: '', notes: '', assetUrl: null, assetSize: null, checksumsUrl: null },
    game_displays: { displays: [{ id: '1', device: '1', name: 'Fixture', width: 1920, height: 1080, primary: true, number: 1 }], last: null },
    pc_checks: ['ok', 'warn'].map(status => ({ id: `fixture-${status}`, title: `Fixture ${status}`, status, detail: 'Simulated row', admin: false, reboot: false })),
    runtime_status: { packages, mismatch: null }, install_runtimes: packages, begin_runtime_batch: 1, find_saves: [], list_save_backups: [],
    current_saves: { dataDir: paths.dataDir, path: `${paths.dataDir}\\saves`, slots: 3, otherProfiles: 0, newest: 1700000000, label: null },
    benchmark_history: { active: false, cacheReady: true, virageInstalled: false, downloading: false, virageVersion: null, runs: [] },
    list_mods: { folders: [{ path: paths.modsDir, exists: true, default: true, fromEnv: false }], mods: [], noMods: false, warnings: [], vise: null, quitGame: null, updates: {} },
    list_mod_profiles: null, load_vram_observed: null, hardware_changes: [], update_settled: null,
    measure_network: { adapter: { medium: 'cable', linkMbps: 1000 }, router: { sent: 50, received: 25, medianMs: 2.3, worstMs: 4.1, jitterMs: 0.4 },
      internet: ['Cloudflare', 'Google'].map(name => ({ name, times: { sent: 50, received: 50, medianMs: 60, worstMs: 90, jitterMs: 5 } })),
      names: ['own', 'Cloudflare'].map(name => ({ name, times: { sent: 7, received: 7, medianMs: 13, worstMs: 14, jitterMs: 1.4 } })), findings: ['routerSparing', 'sound'] },
    load_bindings: { source: { path: '', digest: null }, path: '', exists: true, error: null, bindings: { enabled: true, sensitivity: 1, nativeAim: true,
      aimSensitivity: 1, invertY: false, menuMouse: true, prompts: 'auto', keyboardDriving: true, vehicleAutoCenter: 'auto', gasRiseMs: 0, nativeActions: true,
      aircraftBumperYaw: false, aircraftTenkeyless: false, autoPadLayout: true, wheelWeaponSwitch: true, sprintMode: 'click', keys: {}, others: [] } },
  }
}

/** Runs in the page before any launcher script. Calls are kept so a test can read what was sent. */
export function bridge(table) {
  let next = 0
  window.__calls = []
  window.__unanswered = new Set()
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } },
    convertFileSrc: path => path,
    transformCallback(callback) { const id = ++next; window[`_${id}`] = callback; return id },
    unregisterCallback() {},
    async invoke(command, args) {
      if (command === 'plugin:event|listen') return ++next
      if (command.startsWith('plugin:')) return command.includes('scale') ? 1 : /is_/.test(command) ? false : null
      window.__calls.push({ command, args: structuredClone(args ?? null) })
      if (command in table) return structuredClone(table[command])
      if (!command.startsWith('save_')) window.__unanswered.add(command)
      return null
    },
  }
}
