import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import test from 'node:test'
import ts from 'typescript'

const src = path => readFileSync(new URL('../src/' + path, import.meta.url), 'utf8')

// These modules import nothing, so each one runs on its own.
function load(path) {
  const { outputText } = ts.transpileModule(src(path), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
  })
  const module = { exports: {} }
  new Function('module', 'exports', outputText)(module, module.exports)
  return module.exports
}

const { greetingKey, clockParts, msToNextMinute, prefersHour12 } = load('greeting.ts')
const { barAdvice, buildNotifications, sortNotifications, highestLevel, NotificationCentre } = load('notifications.ts')
const { settingsAreas, areaOfSection, settingsStops, nextSettingsStop, performanceKeys } = load('pages/settings/areas.ts')

test('the greeting follows the local hour', () => {
  const expected = hour => hour >= 5 && hour < 12 ? 'Good morning' : hour >= 12 && hour < 19 ? 'Good afternoon' : 'Good evening'
  for (let hour = 0; hour < 24; hour++) assert.equal(greetingKey(hour), expected(hour), 'hour ' + hour)
  assert.equal(greetingKey(4), 'Good evening')
  assert.equal(greetingKey(5), 'Good morning')
  assert.equal(greetingKey(11.9), 'Good morning')
  assert.equal(greetingKey(12), 'Good afternoon')
  assert.equal(greetingKey(18), 'Good afternoon')
  assert.equal(greetingKey(19), 'Good evening')
  assert.equal(greetingKey(24), 'Good evening')
  assert.equal(greetingKey(-1), 'Good evening')
})

test('coming back wins over the time of day and the greeting names nobody', () => {
  for (const hour of [0, 8, 13, 22]) assert.equal(greetingKey(hour, true), 'Welcome back!')
  const source = src('greeting.ts') + src('topbar.ts')
  assert.doesNotMatch(source, /username|userName|USERPROFILE|os\.userInfo|homedir/i)
})

test('the clock uses 12 or 24 hours as asked and never shows seconds', () => {
  const afternoon = new Date(2026, 11, 25, 12, 45, 30)
  const twelve = clockParts(afternoon, 'en-US', true)
  assert.match(twelve.time, /^12:45\s?PM$/)
  assert.equal(clockParts(afternoon, 'en-US', false).time, '12:45')
  assert.equal(clockParts(new Date(2026, 11, 25, 0, 5), 'es', false).time, '0:05')
  assert.match(clockParts(new Date(2026, 11, 25, 21, 5), 'es-MX', true).time, /^9:05\s?p\.\s?m\.$/)
  assert.match(twelve.date, /Dec 25, 2026/)
  assert.match(clockParts(afternoon, 'es', true).date, /^25 dic 2026$/)
  // The language decides when the system has no habit to report.
  assert.equal(clockParts(afternoon, 'de').time, '12:45')
  assert.match(clockParts(afternoon, 'en-US').time, /PM$/)
  // An unknown language does not break the top bar.
  assert.equal(clockParts(afternoon, 'not a language', false).time, '12:45')
  assert.equal(prefersHour12('en-US'), true)
  assert.equal(prefersHour12('de-DE'), false)
  assert.equal(prefersHour12('not a language'), undefined)
})

test('the clock wakes once a minute, on the minute, and never faster than a second', () => {
  assert.equal(msToNextMinute(new Date(2026, 0, 1, 10, 0, 0, 0)), 60_000)
  assert.equal(msToNextMinute(new Date(2026, 0, 1, 10, 0, 30, 0)), 30_000)
  assert.equal(msToNextMinute(new Date(2026, 0, 1, 10, 0, 58, 500)), 1500)
  assert.equal(msToNextMinute(new Date(2026, 0, 1, 10, 0, 59, 900)), 1000)
  const topbar = src('topbar.ts')
  assert.doesNotMatch(topbar, /setInterval|requestAnimationFrame/)
  assert.match(topbar, /setTimeout\(tick, wait\)/)
})

const everything = {
  update: { version: '2.0.1', title: 'Orion 2.0.1 is available' },
  shaders: { title: 'Shaders ready' },
  notice: { text: 'Saved', error: false },
  saveError: { title: 'Save failed', detail: 'disk' },
  vram: { verdict: 'tight', title: 'Tight VRAM fit' },
  runtimes: { title: 'Runtimes pending: 2' },
  checks: [
    { id: 'pagefile', status: 'warn', title: 'Page file' },
    { id: 'driver', status: 'bad', title: 'Graphics driver' },
  ],
  gameFiles: { title: 'Game files need repair' },
  crash: { id: 'c1', title: 'Out of memory', detail: 'The game closed unexpectedly' },
}

test('each source gets its level', () => {
  const levels = Object.fromEntries(buildNotifications(everything).map(item => [item.id, item.level]))
  assert.deepEqual(levels, {
    'crash:c1': 'critical', gamefiles: 'critical', 'check:driver': 'critical',
    'check:pagefile': 'warning', runtimes: 'warning', 'vram:tight': 'warning', 'save-error': 'warning',
    'notice:Saved': 'info', 'shaders:Shaders ready': 'info', 'update:2.0.1': 'info',
  })
  assert.equal(buildNotifications({ notice: { text: 'Could not save', error: true } })[0].level, 'warning')
  assert.equal(buildNotifications({ vram: { verdict: 'over', title: 'Over' } })[0].id, 'vram:over')
  assert.deepEqual(buildNotifications({}), [])
  assert.deepEqual(buildNotifications({ notice: { text: '', error: false }, checks: [] }), [])
})

test('Resizable BAR is offered only with steps for this PC, once per start and never as a fault', () => {
  const row = { id: 'pcie', status: 'info', title: 'Resizable BAR', guide: 'bar-bios' }
  assert.equal(barAdvice([{ id: 'gpu' }, row]), row)
  assert.equal(barAdvice([{ ...row, guide: null }]), undefined, 'on, unsupported or legacy start')
  assert.equal(barAdvice([{ id: 'dxr', guide: 'bar-bios' }]), undefined)
  assert.equal(buildNotifications({ checks: [row] })[0].level, 'info')

  // The dialog itself: what stops it, and what its answers do.
  const run = async ({ checks = [row], stored = null, first = false, busy = false, other = false, hide = false, open = false } = {}) => {
    const seen = { asked: 0, tabs: [], saved: [] }
    const deps = {
      './confirm': { confirmAction: async (_title, body) => { seen.asked++; seen.body = body; return open } },
      './i18n': { t: key => key }, './notifications': { barAdvice },
      './pages/setup-review': { renderSetupSteps: key => `<ol data-key="${key}"></ol>` },
      './render': { isBusyProcess: () => busy, tx: key => key },
      './shell': { selectTab: tab => seen.tabs.push(tab) },
      './state': { state: { setupChecks: checks, firstRunPending: first, starting: false } },
    }
    const { outputText } = ts.transpileModule(src('bios-advice.ts'), {
      compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
    })
    const module = { exports: {} }
    new Function('module', 'exports', 'require', 'document', 'localStorage', outputText)(
      module, module.exports, name => deps[name],
      { querySelector: query => query === 'dialog[open]' ? (other ? {} : null) : { checked: hide } },
      { getItem: () => stored, setItem: (...pair) => seen.saved.push(pair) })
    await module.exports.offerBar()
    return seen
  }
  return (async () => {
    const later = await run()
    assert.deepEqual([later.asked, later.tabs, later.saved], [1, [], []])
    assert.match(later.body, /data-key="bar-bios"/)
    assert.deepEqual((await run({ open: true })).tabs, ['Setup'])
    assert.deepEqual((await run({ hide: true })).saved, [['orion.bar-advice.hidden', '1']])
    for (const quiet of [{ checks: [] }, { stored: '1' }, { first: true }, { busy: true }, { other: true }]) {
      assert.equal((await run(quiet)).asked, 0, JSON.stringify(quiet))
    }
  })()
})

test('notifications are ordered critical, warning, information and keep source order inside a level', () => {
  assert.deepEqual(buildNotifications(everything).map(item => item.id), [
    'crash:c1', 'gamefiles', 'check:driver',
    'check:pagefile', 'runtimes', 'vram:tight', 'save-error',
    'notice:Saved', 'shaders:Shaders ready', 'update:2.0.1',
  ])
  const mixed = [
    { id: 'a', level: 'info', title: 'a' }, { id: 'b', level: 'critical', title: 'b' },
    { id: 'c', level: 'warning', title: 'c' }, { id: 'd', level: 'info', title: 'd' }, { id: 'e', level: 'critical', title: 'e' },
  ]
  assert.deepEqual(sortNotifications(mixed).map(item => item.id), ['b', 'e', 'c', 'a', 'd'])
  assert.deepEqual(mixed.map(item => item.id), ['a', 'b', 'c', 'd', 'e'], 'the input is left alone')
  assert.equal(highestLevel(mixed), 'critical')
  assert.equal(highestLevel(mixed.filter(item => item.level !== 'critical')), 'warning')
  assert.equal(highestLevel([]), undefined)
})

test('one thing reported twice is listed once', () => {
  const items = buildNotifications({
    checks: [{ id: 'gpu', status: 'warn', title: 'first' }, { id: 'gpu', status: 'bad', title: 'second' }],
  })
  assert.equal(items.length, 1)
  assert.equal(items[0].title, 'first')
})

test('unread is counted in memory and a returning entry is new again', () => {
  const centre = new NotificationCentre()
  assert.equal(centre.unread, 0)
  assert.equal(centre.unreadLevel, undefined)
  centre.set(buildNotifications({ update: everything.update, runtimes: everything.runtimes }))
  assert.equal(centre.unread, 2)
  assert.equal(centre.unreadLevel, 'warning')
  assert.equal(centre.isUnread('runtimes'), true)
  centre.markAllRead()
  assert.equal(centre.unread, 0)
  assert.equal(centre.unreadLevel, undefined)
  assert.equal(centre.items.length, 2, 'read entries stay listed')
  // A redraw with the same entries does not bring the dot back.
  centre.set(buildNotifications({ update: everything.update, runtimes: everything.runtimes }))
  assert.equal(centre.unread, 0)
  // Something new is unread on its own, and takes the dot's level.
  centre.set(buildNotifications({ update: everything.update, runtimes: everything.runtimes, crash: everything.crash }))
  assert.equal(centre.unread, 1)
  assert.equal(centre.unreadLevel, 'critical')
  assert.equal(centre.items[0].id, 'crash:c1')
  assert.equal(centre.isUnread('update:2.0.1'), false)
  centre.markAllRead()
  // Gone and back: it counts again.
  centre.set(buildNotifications({ update: everything.update }))
  centre.set(buildNotifications({ update: everything.update, runtimes: everything.runtimes }))
  assert.equal(centre.unread, 1)
  assert.equal(centre.isUnread('runtimes'), true)
  assert.equal(centre.isUnread('missing'), false)
  const store = src('notifications.ts') + src('topbar.ts')
  assert.doesNotMatch(store, /localStorage|sessionStorage|invoke\(|fetch\(/, 'unread state is not stored or sent anywhere')
})

test('the five Settings tabs cover every section once and lose none', () => {
  assert.deepEqual(settingsAreas.map(area => area.id), ['general', 'graphics', 'performance', 'controls', 'advanced'])
  const sections = settingsAreas.flatMap(area => area.sections)
  assert.deepEqual([...sections].sort(), ['advanced', 'controls', 'display', 'game', 'graphics', 'launcher'])
  assert.equal(new Set(sections).size, sections.length)
  const list = /export const settingsTabs[^=]*= \[([\s\S]*?)\n\]/.exec(src('controls.ts'))[1]
  const declared = [...list.matchAll(/\bid: '([a-z]+)'/g)].map(match => match[1])
  assert.deepEqual([...declared].sort(), [...sections].sort(), 'every section of Settings has a tab, and only those')
  assert.equal(areaOfSection('display'), 'graphics')
  assert.equal(areaOfSection('launcher'), 'general')
  assert.equal(areaOfSection('keybinds'), 'controls')
  assert.equal(areaOfSection('buttons'), 'controls')
  assert.equal(areaOfSection('experimental'), 'advanced')
  assert.equal(areaOfSection('version'), 'general')
  assert.equal(areaOfSection('unknown'), 'general')
  assert.ok(performanceKeys.has('frame_rate') && performanceKeys.has('upscaler') && performanceKeys.has('cardBudget'))
})

test('Q and E walk every Settings stop in tab order and wrap', () => {
  assert.deepEqual([...settingsStops], ['game', 'launcher', 'graphics', 'display', 'performance', 'controls', 'advanced'])
  assert.equal(nextSettingsStop('display', '', 1), 'performance')
  assert.equal(nextSettingsStop('display', 'performance', 1), 'controls')
  assert.equal(nextSettingsStop('graphics', 'performance', -1), 'display')
  assert.equal(nextSettingsStop('advanced', '', 1), 'game')
  assert.equal(nextSettingsStop('game', '', -1), 'advanced')
  assert.equal(nextSettingsStop('keybinds', '', 1), 'advanced')
  assert.equal(nextSettingsStop('experimental', '', -1), 'controls')
})

test('the shell shows the version from its one source and keeps names and paths out of Home', () => {
  const shell = src('shell.ts')
  assert.match(shell, /class="orion-foot"><b>Orion<\/b><bdi dir="ltr">v\$\{esc\(state\.boot\.appVersion\)\}<\/bdi>/)
  assert.doesNotMatch(shell + src('topbar.ts') + src('pages/home.ts'), /v?2\.0\.0/)
  const home = src('pages/home.ts')
  assert.doesNotMatch(home, /paths\.(gameDir|larpExe|dataDir|cacheDir)\b(?!\s*(\)|&&|\?|!))[^\n]*esc\(/, 'no folder is printed')
  assert.doesNotMatch(home, /mod-path|bdi class="path/)
  const topbar = src('topbar.ts')
  assert.match(topbar, /id="notif-btn"[^>]*popovertarget="notif-panel"/)
  assert.match(topbar, /<div class="notif-panel" popover id="notif-panel" role="dialog"/)
})

test('every language has the words of the new shell', () => {
  const keys = ['Good morning', 'Good afternoon', 'Good evening', 'Welcome back!', 'Notifications', 'Notifications · {0} unread',
    'No notifications', 'Critical', 'Local time', 'Search in settings', 'System status', 'Game found', 'Game not found',
    'Recent activity', 'Update available', 'Customize', 'Enjoy', 'Your experience,', 'our focus.', '{0} need attention',
    'Runtimes pending: {0}', 'Tight VRAM fit', 'Over the VRAM budget', 'Profile',
    'Settings that change frame rate, input delay and memory, gathered from Graphics, Display and Advanced.']
  const files = readdirSync(new URL('../src/locales/', import.meta.url)).filter(name => name.endsWith('.ts'))
  assert.ok(files.length >= 14)
  for (const file of files) {
    const text = src('locales/' + file)
    for (const key of keys) {
      const start = '  ' + JSON.stringify(key) + ': '
      const line = text.split(/\r?\n/).find(row => row.startsWith(start))
      assert.ok(line, file + ' ' + key)
      const value = JSON.parse(line.slice(start.length).replace(/,$/, ''))
      assert.ok(value.trim(), file + ' ' + key)
      assert.doesNotMatch(value, /[?\ufffd\u2014]/u, file + ' ' + key)
      for (const slot of key.match(/\{\d\}/g) ?? []) assert.ok(value.includes(slot), file + ' ' + key + ' keeps ' + slot)
    }
  }
  const es = src('locales/es.ts')
  for (const [key, value] of [['Good morning', 'Buenos días'], ['Good afternoon', 'Buenas tardes'], ['Good evening', 'Buenas noches'],
    ['Welcome back!', '¡Hola de nuevo!'], ['Search in settings', 'Buscar en ajustes']]) {
    assert.ok(es.includes('  ' + JSON.stringify(key) + ': ' + JSON.stringify(value) + ','), key)
  }
})

test('paths on screen never carry the account name', () => {
  const { shownPath } = load('shown-path.ts')
  assert.equal(shownPath('C:\\Users\\Some One\\Games\\data'), '%USERPROFILE%\\Games\\data')
  assert.equal(shownPath('\\\\?\\c:/users/someone/data'), '%USERPROFILE%/data')
  assert.equal(shownPath('C:\\Users\\someone'), '%USERPROFILE%')
  assert.equal(shownPath('/home/someone/games'), '~/games')
  for (const kept of ['D:\\Games\\data', 'D:\\Backup\\Users\\list', '/opt/games', '', 'bindings.ini']) assert.equal(shownPath(kept), kept)
  // Every place that prints a path goes through it; actions keep the real one.
  // A save slot's names and a backup's id are not paths.
  for (const file of ['mods.ts', 'pages/mods.ts', 'pages/first-run.ts', 'pages/saves.ts', 'pages/saves/confirm.ts', 'runner-actions.ts']) {
    assert.doesNotMatch(src(file), /<bdi[^>]*dir="ltr"[^>]*>\$\{esc\((?!shownPath|slot\.|backup\.id\))/, file)
  }
  assert.match(src('pages/play.ts'), /t\('Game folder'\), shownPath\(state\.config\.paths\.gameDir\)/)
})
