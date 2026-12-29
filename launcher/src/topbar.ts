// The top bar: a greeting that opens the notification centre, and the local clock.
import { backendText } from './backend-text'
import { icons } from './controls'
import { clockParts, greetingKey, msToNextMinute, prefersHour12 } from './greeting'
import { getLanguage, t } from './i18n'
import {
  barAdvice, buildNotifications, NotificationCentre, type AppNotification, type NotificationAction, type NotificationSources,
} from './notifications'
import { gameFileWarning } from './pages/play'
import { el, selectedRuntimes, tx } from './render'
import { state } from './state'
import { esc } from './ui'
import { currentFit, fitReasonLines } from './vram-fit'

const centre = new NotificationCentre()
const bell = `<svg class="notif-bell" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 10a6 6 0 1 1 12 0c0 4.5 1.8 6 1.8 6H4.2s1.8-1.5 1.8-6Z"/><path d="M10 19.5a2.2 2.2 0 0 0 4 0"/></svg>`
const levelIcons = { critical: icons.warn, warning: icons.warn, info: icons.info }
const levelLabels = { critical: 'Critical', warning: 'Warning', info: 'Info' }

// "Welcome back" shows for a minute after the launcher opens for a returning
// player, and after it wakes from a game session or from being minimised.
let returningUntil = 0
let clockTimer: number | undefined
let listening = false
let drawn = ''

function orionBar(): string {
  return `<div class="orion-bar" data-tauri-drag-region>
      <span class="orion-bar-label" data-tauri-drag-region>${tx('Game Launcher')}</span>
      <span class="orion-bar-gap" data-tauri-drag-region></span>
      <button type="button" class="notif-btn" id="notif-btn" popovertarget="notif-panel" aria-haspopup="dialog">
        ${bell}<span class="notif-greeting" id="notif-greeting" dir="auto"></span><i class="notif-dot" id="notif-dot" hidden></i>
      </button>
      <div class="orion-clock" role="group" aria-label="${tx('Local time')}">
        ${icons.clock}
        <div class="orion-clock-text"><time id="clock-time" dir="auto"></time><span id="clock-date" dir="auto"></span></div>
      </div>
    </div>
    <div class="notif-panel" popover id="notif-panel" role="dialog" aria-labelledby="notif-title" tabindex="-1">
      <div class="notif-head">
        <h2 id="notif-title">${tx('Notifications')}</h2>
        <button type="button" class="btn sm icon-only ghost" popovertarget="notif-panel" popovertargetaction="hide"
          aria-label="${tx('Close')}" title="${tx('Close')}">${icons.close}</button>
      </div>
      <ul class="notif-list" id="notif-list"></ul>
    </div>`
}

function open(label: string, target: Omit<NotificationAction, 'label'>): NotificationAction {
  return { label: t(label), ...target }
}

function sources(): NotificationSources {
  const result: NotificationSources = {}
  const crash = state.process?.crash
  if (crash) {
    result.crash = {
      id: crash.id,
      title: crash.confidence === 'unknown' ? t('Possible cause · {0}', t(crash.likelyCause)) : t(crash.likelyCause),
      detail: t('The game closed unexpectedly'),
      action: open('View crash details', { action: 'view-crash' }),
    }
  }
  if (!state.firstRunPending) {
    const files = gameFileWarning()
    if (files) result.gameFiles = { title: files, action: open('Open System', { tab: 'Setup' }) }
  }
  result.checks = state.setupChecks
    .filter(check => (check.status === 'bad' || check.status === 'warn' || check === barAdvice(state.setupChecks)) && check.id !== 'gamefiles')
    .map(check => ({
      id: check.id, status: check.status as 'bad' | 'warn' | 'info', title: t(check.title),
      detail: check.detail && check.detail !== check.title ? backendText(check.detail) : undefined,
      action: open('Open System', { tab: 'Setup' }),
    }))
  if (state.runtimesChecked && state.settingsLoaded) {
    const pending = selectedRuntimes().pending.length
    if (pending) result.runtimes = { title: t('Runtimes pending: {0}', pending), action: open('Show', { tab: 'Runtimes' }) }
  }
  const fit = currentFit()
  if (fit.budget_gb && fit.verdict !== 'fits') {
    result.vram = {
      verdict: fit.verdict,
      title: t(fit.verdict === 'over' ? 'Over the VRAM budget' : 'Tight VRAM fit'),
      detail: fitReasonLines(fit).join(' '),
      action: open('Graphics', { jump: 'graphics' }),
    }
  }
  if (state.saveError && !state.savingCount) {
    result.saveError = { title: t('Save failed'), detail: backendText(state.saveError.message) }
  }
  const notice = state.notice
  const first = notice?.actions?.[0]
  if (notice && !(crash && first?.action === 'view-crash')) {
    result.notice = {
      text: backendText(notice.text), error: notice.error,
      action: first ? { label: t(first.label), action: first.action } : undefined,
    }
  }
  if (state.shaderResult && !state.process?.active) {
    result.shaders = { title: state.shaderStats.summary(state.shaderResult.interrupted, t, getLanguage()) }
  }
  const info = state.updateInfo
  if (info?.updateAvailable && !['manual', 'off'].includes(state.boot?.platform?.updateMode ?? '')) {
    result.update = {
      version: info.latestVersion, title: t('Orion {0} is available', info.latestVersion),
      detail: t('Installed v{0}', state.boot.appVersion),
      action: open('Update', { action: 'review-update' }),
    }
  }
  return result
}

function actionButton(action: NotificationAction | undefined): string {
  if (!action) return ''
  const target = action.action ? `data-action="${esc(action.action)}"`
    : action.tab ? `data-tab="${esc(action.tab)}"`
    : action.jump ? `data-jump-settings="${esc(action.jump)}"` : ''
  return target ? `<button type="button" class="btn sm" data-leave-home ${target}><span>${esc(action.label)}</span></button>` : ''
}

function renderItem(item: AppNotification): string {
  return `<li class="notif-item${centre.isUnread(item.id) ? ' is-unread' : ''}" data-level="${item.level}">
    <span class="notif-level" aria-hidden="true">${levelIcons[item.level]}</span>
    <div class="notif-copy">
      <span class="notif-tag">${tx(levelLabels[item.level])}</span>
      <strong dir="auto">${esc(item.title)}</strong>
      ${item.detail ? `<p dir="auto">${esc(item.detail)}</p>` : ''}
    </div>
    ${actionButton(item.action)}
  </li>`
}

function drawList(): void {
  const list = el('notif-list')
  if (!list) return
  const html = centre.items.length
    ? centre.items.map(renderItem).join('')
    : `<li class="notif-empty" role="status">${tx('No notifications')}</li>`
  if (html === drawn && list.childElementCount) return
  drawn = html
  list.innerHTML = html
}

function drawButton(): void {
  const button = el('notif-btn')
  if (!button) return
  const now = new Date()
  const greeting = t(greetingKey(now.getHours(), Date.now() < returningUntil))
  const text = el('notif-greeting')!
  if (text.textContent !== greeting) text.textContent = greeting
  const unread = centre.unread
  const dot = el('notif-dot')!
  dot.hidden = unread === 0
  dot.dataset.level = centre.unreadLevel ?? ''
  const label = greeting + ' · ' + (unread ? t('Notifications · {0} unread', unread) : t('Notifications'))
  if (button.getAttribute('aria-label') !== label) {
    button.setAttribute('aria-label', label)
    button.title = unread ? t('Notifications · {0} unread', unread) : t('Notifications')
  }
}

function drawClock(): void {
  const time = el('clock-time')
  const date = el('clock-date')
  if (!time || !date) return
  const now = new Date()
  const parts = clockParts(now, getLanguage(), prefersHour12(navigator.languages))
  if (time.textContent !== parts.time) time.textContent = parts.time
  if (date.textContent !== parts.date) date.textContent = parts.date
  time.setAttribute('datetime', now.toISOString().slice(0, 16))
}

function tick(): void {
  drawClock()
  drawButton()
  window.clearTimeout(clockTimer)
  const now = new Date()
  const untilGreeting = returningUntil - Date.now()
  const wait = untilGreeting > 0 ? Math.min(msToNextMinute(now), Math.max(1000, untilGreeting)) : msToNextMinute(now)
  clockTimer = window.setTimeout(tick, wait)
}

function positionPanel(): void {
  const panel = el('notif-panel')
  const button = el('notif-btn')
  if (!panel?.matches(':popover-open') || !button) return
  const anchor = button.getBoundingClientRect()
  const { width } = panel.getBoundingClientRect()
  const margin = 12
  const left = document.documentElement.dir === 'rtl' ? anchor.left : anchor.right - width
  panel.style.left = Math.max(margin, Math.min(left, window.innerWidth - width - margin)) + 'px'
  panel.style.top = anchor.bottom + 8 + 'px'
  panel.style.maxHeight = Math.max(160, window.innerHeight - anchor.bottom - 8 - margin) + 'px'
}

/** Read every source again. Cheap enough to run with each chrome update. */
function syncNotifications(): void {
  if (!el('notif-btn')) return
  centre.set(buildNotifications(sources()))
  const panel = el('notif-panel')
  // An open list is being read: what it shows is seen.
  if (panel?.matches(':popover-open')) {
    drawList()
    centre.markAllRead()
  }
  drawButton()
}

/** Wire the bar that mountShell just drew. The clock and its timer start once. */
function mountOrionBar(): void {
  const panel = el('notif-panel')
  const button = el('notif-btn')
  if (!panel || !button) return
  drawn = ''
  panel.addEventListener('beforetoggle', event => {
    if ((event as ToggleEvent).newState !== 'open') return
    centre.set(buildNotifications(sources()))
    drawList()
  })
  panel.addEventListener('toggle', event => {
    const opened = (event as ToggleEvent).newState === 'open'
    button.setAttribute('aria-expanded', String(opened))
    if (!opened) return
    positionPanel()
    centre.markAllRead()
    drawButton()
    const first = panel.querySelector<HTMLElement>('.notif-list button')
    ;(first ?? panel).focus({ preventScroll: true })
  })
  panel.addEventListener('click', event => {
    if ((event.target as Element).closest('.notif-list button')) panel.hidePopover()
  })
  button.setAttribute('aria-expanded', 'false')
  if (!listening) {
    listening = true
    if (state.boot && !state.boot.firstRun) returningUntil = Date.now() + 60_000
    window.addEventListener('resize', positionPanel)
    window.addEventListener('orion-wake', () => {
      returningUntil = Date.now() + 60_000
      tick()
    })
    document.addEventListener('visibilitychange', () => {
      if (!document.hidden) tick()
    })
  }
  syncNotifications()
  tick()
}

export { mountOrionBar, orionBar, syncNotifications }
