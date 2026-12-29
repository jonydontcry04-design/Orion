import { invoke } from '@tauri-apps/api/core'
import type { Crash } from '../api/diagnostics'
import { icons } from '../controls'
import { setNotice } from '../feedback'
import { t } from '../i18n'
import { el, tx } from '../render'
import { state } from '../state'
import { esc } from '../ui'
import { views } from '../views'

export function renderCrashCard(crash: Crash): string {
  const status = crash.exceptionCode ?? crash.exitCode
  const code = status == null ? '' : '0x' + status.toString(16).toUpperCase().padStart(8, '0')
  const details = [code, crash.removalReason, crash.faultingModule].filter(Boolean).join(' · ')
  const title = crash.confidence === 'unknown'
    ? tx('Possible cause · {0}', t(crash.likelyCause))
    : tx(crash.likelyCause)
  return `
    <div class="crash-head">
      <h2 id="crash-title" dir="auto">${title}</h2>
      <button type="button" class="notice-close" id="dismiss-crash" aria-label="${tx('Dismiss')}">${icons.close}</button>
    </div>
    <ol>${crash.nextSteps.map(step => `<li><bdi>${tx(step)}</bdi></li>`).join('')}</ol>
    <div class="console-actions">
      ${crash.id === 'mission-call' || crash.id === 'mission-read' ? `<button type="button" class="btn sm" data-tab="Saves">${icons.folder}<span>${tx('Saves')}</span></button>` : ''}
      ${state.config?.launch.disableNativeMods !== false ? '' : `<button type="button" class="btn sm" data-action="retry-without-mods">${icons.play}<span>${tx('Play once without mods')}</span></button>`}
      <button type="button" class="btn sm" id="restore-good" data-action="profile-restore-good" hidden>${icons.revert}<span>${tx('Restore last working settings')}</span></button>
      <button type="button" class="btn sm primary" data-action="copy-diagnostics">${icons.copy}<span>${tx('Copy report')}</span></button>
      <button type="button" class="btn sm" data-action="report-issue">${tx('Report issue')}</button>
      <button type="button" class="btn sm" id="view-crash-log" data-tab="Logs">${icons.console}<span>${tx('View log')}</span></button>
      ${details ? `<code dir="ltr">${esc(details)}</code>` : ''}
    </div>`
}

// Only when an earlier game went well with other settings than those in use.
async function offerKnownGood(): Promise<void> {
  const button = el('restore-good')
  if (!button || !state.config) return
  try {
    button.hidden = !await invoke<boolean>('known_good', { config: state.config })
  } catch {
    // The card's other ways out do not depend on this one.
  }
}

// IDs describe the diagnosis and can recur on a later run. An active status
// clears the previous diagnosis, including a notice the player dismissed.
let announcedCrash: string | undefined
let crashNotice: typeof state.notice

export function updateCrashCard(): void {
  const host = el('crash-card')
  const crash = state.process?.crash
  if (crashNotice && (host || !crash)) {
    if (state.notice === crashNotice) setNotice()
    crashNotice = undefined
  }
  if (!crash) announcedCrash = undefined
  if (!host) {
    if (crash && announcedCrash !== crash.id) {
      announcedCrash = crash.id
      setNotice('The game closed unexpectedly', true, [
        { label: 'View crash details', action: 'view-crash', primary: true },
      ])
      crashNotice = state.notice
      el('notice')?.scrollIntoView({ block: 'nearest' })
    }
    return
  }
  if (!crash) {
    if (host.hidden) return
    host.hidden = true
    host.replaceChildren()
    return
  }
  // Chrome also refreshes on unrelated settings and hardware changes.
  // Keep focus and selection in the card until the next run or dismissal.
  if (!host.hidden && announcedCrash === crash.id) return
  announcedCrash = crash.id
  host.innerHTML = renderCrashCard(crash)
  host.hidden = false
  void offerKnownGood()
  el('dismiss-crash')!.onclick = () => {
    if (state.updateInstalling || !state.process) return
    state.process.crash = null
    views.updateChrome()
    el('topbar-launch')?.focus({ preventScroll: true })
  }
  // The delegated data-tab handler navigates after this local click handler.
  el('view-crash-log')!.onclick = () => {
    if (state.updateInstalling) return
    state.logFilter = 'problems'
    state.logSearch = ''
    state.autoScroll = true
  }
  host.scrollIntoView({ block: 'nearest' })
}
