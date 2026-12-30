// Home: the hero banner and a few cards. Every figure comes from state the launcher
// already holds. A card with nothing real to say is left out.
import { invoke } from '@tauri-apps/api/core'
import { artIcon } from '../art'
import { icons } from '../controls'
import { getLanguage, t } from '../i18n'
import { liveView, startLive } from '../live'
import { orionLockup, orionScene } from '../orion-scene'
import { shadersReady } from '../preparation'
import { renderProfileSelect } from '../profiles'
import { compactGpuName, el, replaceContent, selectedRuntimes, tx } from '../render'
import { state } from '../state'
import { esc } from '../ui'
import { currentFit } from '../vram-fit'
import { firstRunPlayHint, firstRunReady } from './first-run'
import { gameFileWarning, graphicsSummary } from './play'
import { playtimeLabel } from './saves'
import { renderConsoleProfileControl } from './settings/presets'

let playtime: number | null = null
let playtimeRequest = 0
const drawn = new Map<string, string>()

/** The frame of the page. The cards are filled and refreshed by updateHome. */
function homeView(): string {
  drawn.clear()
  return `<div class="home-view" id="home-view">
    <section class="home-hero" aria-label="Orion · ${tx('Game Launcher')}">
      ${orionScene()}
      <div class="hero-lockup">
        ${orionLockup()}
        <p class="hero-tags"><span>${tx('Play the game')}</span><i></i><span>${tx('Customize')}</span><i></i><span>${tx('Enjoy')}</span></p>
      </div>
    </section>
    ${liveView()}
    <div class="home-cards" id="home-cards"></div>
  </div>`
}

type Row = [state: 'ok' | 'warn' | 'idle', label: string, value: string]

function rows(list: Row[]): string {
  return `<dl class="o-rows">${list.map(([mark, label, value]) =>
    `<div class="o-row ${mark}"><dt><i class="o-dot" aria-hidden="true"></i>${esc(label)}</dt><dd><bdi>${esc(value)}</bdi></dd></div>`).join('')}</dl>`
}

function chip(kind: 'ok' | 'warn' | 'idle', text: string): string {
  return `<span class="o-chip ${kind}">${esc(text)}</span>`
}

function statusCard(): string {
  const warning = state.firstRunPending ? '' : gameFileWarning()
  const ready = firstRunReady() && !warning
  const issues = state.setupChecks.filter(check => check.status === 'bad' || check.status === 'warn').length
  const { recommended, pending, verified } = selectedRuntimes()
  const checked = state.runtimesChecked && recommended.length > 0
  const preparing = !!state.process?.active && state.process.kind === 'shaders'
  const prepared = shadersReady()
  return `${chip(ready ? 'ok' : 'warn', ready ? t('Ready to play') : warning || firstRunPlayHint())}
    ${rows([
      [state.setupLoading || !state.setupChecks.length ? 'idle' : issues ? 'warn' : 'ok', t('PC checks'),
        state.setupLoading ? t('Checking…') : !state.setupChecks.length ? t('Not checked')
          : issues ? t('{0} need attention', issues) : t('Ready')],
      [!checked ? 'idle' : pending.length ? 'warn' : 'ok', t('Runtimes'),
        checked ? t('{0}/{1} Verified', verified, recommended.length) : t('Not checked')],
      [prepared ? 'ok' : 'idle', t('Shaders'),
        preparing ? t('Preparing shaders') : prepared ? t('Shaders ready') : t('Not checked')],
    ])}
    <div class="o-card-foot"><button type="button" class="btn sm ghost" data-tab="Setup">${tx('Open System')}</button></div>`
}

function gameCard(): string {
  // Only whether the folder was found. The path itself stays in Settings.
  const found = state.pathStates.gameDir.state === 'ok'
  const files = state.setupChecks.find(check => check.id === 'gamefiles')
  return `${chip(found ? 'ok' : 'warn', found ? t('Game found') : t('Game not found'))}
    ${rows([
      [found ? 'ok' : 'warn', t('Game folder'), found ? t('Found') : t('Missing')],
      ...(files ? [[files.status === 'bad' ? 'warn' : 'ok', t('Game files'),
        files.status === 'bad' ? t('Fix needed') : t('Verified')] as Row] : []),
    ])}
    <div class="o-card-foot"><button type="button" class="btn sm ghost" data-jump-settings="launcher" data-focus-path="gameDir">
      ${tx(found ? 'Change' : 'Choose folder')}</button></div>`
}

function profileCard(): string {
  return `<div class="o-field"><span class="o-label">${tx('Settings profile')}</span>${renderProfileSelect('play-profile')}</div>
    <div class="o-field"><span class="o-label">${tx('Console profile')}</span>${renderConsoleProfileControl()}</div>
    ${state.settingsLoaded ? `<p class="o-note"><bdi>${esc(graphicsSummary())}</bdi></p>` : ''}
    <div class="o-card-foot"><button type="button" class="btn sm ghost" data-action="manage-profiles" data-leave-home>${tx('Manage profiles')}</button></div>`
}

function vramCard(): string {
  const fit = currentFit()
  const gpu = compactGpuName(state.hardware?.gpu)
  if (!fit.budget_gb) return `<p class="o-note"><bdi>${esc(gpu)}</bdi></p>`
  const number = (value: number) => value.toLocaleString(getLanguage(), { minimumFractionDigits: 1, maximumFractionDigits: 1 })
  const spread = fit.observed ? 0.15 : 0.3
  const range = `${number(Math.max(0, fit.estimated_gb - spread))}–${number(fit.estimated_gb + spread)}`
  const scale = Math.max(fit.estimated_gb, fit.total_vram_gb, fit.budget_gb)
  const used = Math.min(100, 100 * fit.estimated_gb / scale)
  const verdict = fit.verdict === 'fits' ? t('Fits.') : fit.verdict === 'over' ? t('Over the VRAM budget') : t('Tight VRAM fit')
  return `<p class="o-figure"><b dir="ltr">${range}</b> <span>${tx('{0} of {1} GB', '', number(fit.budget_gb)).trim()}</span></p>
    <div class="o-meter ${fit.verdict}" aria-hidden="true" style="--used:${used.toFixed(1)}%;--limit:${(100 * fit.budget_gb / scale).toFixed(1)}%"><i></i></div>
    <p class="o-note">${chip(fit.verdict === 'fits' ? 'ok' : 'warn', verdict)} <bdi>${esc(gpu)}</bdi></p>
    <div class="o-card-foot"><button type="button" class="btn sm ghost" data-jump-settings="graphics">${tx('Graphics')}</button></div>`
}

function updatesCard(): string {
  const mode = state.boot.platform?.updateMode ?? ''
  const automatic = !['manual', 'off'].includes(mode)
  const info = state.updateInfo
  const available = automatic && info?.updateAvailable
  const status = state.updateInstalling ? t('Updating…') : state.updateChecking ? t('Checking…')
    : available ? t('Update available') : automatic && info ? t("You're up to date") : t('Not checked')
  const action = !automatic ? ''
    : available ? `<button type="button" class="btn sm primary" data-action="review-update">${tx('Update v{0}', info!.latestVersion)}</button>`
    : `<button type="button" class="btn sm ghost" data-action="check-update"${state.updateChecking || state.updateInstalling ? ' disabled' : ''}>${tx('Check for updates')}</button>`
  return `<p class="o-figure"><b dir="ltr">ORION V${esc(state.boot.appVersion)}</b></p>
    <p class="o-note">${chip(available ? 'warn' : automatic && info ? 'ok' : 'idle', status)}</p>
    ${action ? `<div class="o-card-foot">${action}</div>` : ''}`
}

function activityCard(): string {
  const label = playtimeLabel(playtime)
  return label ? `<p class="o-note o-activity">${icons.clock}<bdi>${esc(label)}</bdi></p>` : ''
}

const cards: [id: string, title: string, icon: string, body: () => string][] = [
  ['status', 'System status', artIcon('ok'), statusCard],
  ['game', 'Game', artIcon('folder'), gameCard],
  ['profile', 'Profile', artIcon('profile'), profileCard],
  ['vram', 'Approx. VRAM fit', artIcon('vram'), vramCard],
  ['updates', 'Updates', artIcon('refresh'), updatesCard],
  ['activity', 'Recent activity', artIcon('clock'), activityCard],
]

/** Redraw the cards whose content changed. Focus stays where it was. */
function updateHome(): void {
  const host = el('home-cards')
  if (!host || !state.boot || !state.config) return
  startLive()
  for (const [id, title, icon, body] of cards) {
    const html = body()
    let card = el('home-' + id)
    if (!html) {
      card?.remove()
      drawn.delete(id)
      continue
    }
    if (!card) {
      card = document.createElement('article')
      card.className = 'o-card'
      card.id = 'home-' + id
      card.setAttribute('aria-labelledby', 'home-' + id + '-title')
      card.innerHTML = `<header class="o-card-head">${icon}<h2 id="home-${id}-title">${tx(title)}</h2></header><div class="o-card-body" id="home-${id}-body"></div>`
      const next = cards.slice(cards.findIndex(([other]) => other === id) + 1).map(([other]) => el('home-' + other)).find(Boolean)
      host.insertBefore(card, next ?? null)
    }
    if (drawn.get(id) === html) continue
    drawn.set(id, html)
    replaceContent(el('home-' + id + '-body')!, html)
  }
}

/** Total playtime as the launcher records it. No record, no card. */
async function refreshHomePlaytime(): Promise<void> {
  const request = ++playtimeRequest
  const seconds = await invoke<number | null>('playtime_seconds').catch(() => null)
  if (request !== playtimeRequest) return
  playtime = seconds
  updateHome()
}

export { homeView, refreshHomePlaytime, updateHome }
