// Orion shell art and home view. The artwork lives in src/assets.
import { t } from './i18n'
import { startOrionPlanet } from './orion-planet'

export function orionScene(): string {
  return `<div class="orion-scene" aria-hidden="true">
  <canvas class="orion-planet" id="orion-planet"></canvas>
  <div class="orion-scene-veil"></div>
</div>`
}

/** The wordmark of the banner. Decorative: the banner itself is named. */
export function orionLockup(): string {
  return `<div class="orion-home" aria-hidden="true">
    <div class="orion-home-word">${'ORION'.split('').map((c, i) => `<span style="--i:${i}">${c}</span>`).join('')}</div>
    <div class="orion-home-sub"><i></i><span>${t('Game Launcher')}</span><i></i></div>
  </div>`
}

/** The planet of the banner as a small still mark: the ring passes behind the globe and in front of it. */
export function orionPlanetMark(size: number, cls = 'brand-mark'): string {
  const ring = 'M8 63C-4 50 22 30 50 22s52-4 44 12-34 32-58 36-26-1-28-7Z'
  return `<svg class="${cls} planet-mark" width="${size}" height="${size}" viewBox="0 0 100 92" aria-hidden="true" data-tauri-drag-region>
    <defs>
      <radialGradient id="pm-globe" cx="0.66" cy="0.3" r="0.85"><stop offset="0" stop-color="#e9d5ff"/><stop offset="0.28" stop-color="#a855f7"/><stop offset="0.66" stop-color="#4c1d95"/><stop offset="1" stop-color="#12071f"/></radialGradient>
      <linearGradient id="pm-ring" x1="0" y1="1" x2="1" y2="0"><stop offset="0" stop-color="#7925e8"/><stop offset="0.5" stop-color="#f7f3ff"/><stop offset="1" stop-color="#a855f7"/></linearGradient>
      <clipPath id="pm-front"><path d="M0 92V66L100 24V92Z"/></clipPath>
    </defs>
    <path d="${ring}" fill="none" stroke="url(#pm-ring)" stroke-width="3" opacity="0.6"/>
    <circle cx="51" cy="46" r="27" fill="url(#pm-globe)"/>
    <circle cx="51" cy="46" r="27" fill="none" stroke="#c69aff" stroke-opacity="0.55"/>
    <path d="${ring}" fill="none" stroke="url(#pm-ring)" stroke-width="3.4" clip-path="url(#pm-front)"/>
  </svg>`
}

const glyph = (d: string) => `<svg class="nv-ic" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${d}</svg>`

export const navIcons: Record<string, string> = {
  Home: glyph('<path d="M3 11.5 12 4l9 7.5"/><path d="M5.5 10v9.5h4.8v-5.5h3.4v5.5h4.8V10"/>'),
  Settings: glyph('<circle cx="12" cy="12" r="3.2"/><path d="M12 2.8v2.6M12 18.6v2.6M2.8 12h2.6M18.6 12h2.6M5.5 5.5l1.9 1.9M16.6 16.6l1.9 1.9M18.5 5.5l-1.9 1.9M7.4 16.6l-1.9 1.9"/>'),
  Saves: glyph('<path d="M5 3.5h11.5L20.5 7.5v13h-15.5z"/><path d="M8.5 3.5v5h7v-5M8 20.5v-6.5h8v6.5"/>'),
  Mods: glyph('<path d="M4.5 8.5h4a2.2 2.2 0 1 1 4.4 0h4.6v4.4a2.2 2.2 0 1 1 0 4.4v3.2h-13z"/>'),
  System: glyph('<rect x="3" y="4.5" width="18" height="12" rx="1.8"/><path d="M8.5 20h7M12 16.5V20"/>'),
  Website: glyph('<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5c3 3 3 14 0 17M12 3.5c-3 3-3 14 0 17"/>'),
  Community: glyph('<path d="M4 6h16v10H10l-4 3v-3H4z"/>'),
  Support: glyph('<path d="M12 19s-7-4.2-7-9.2A3.8 3.8 0 0 1 12 7.6a3.8 3.8 0 0 1 7 2.2c0 5-7 9.2-7 9.2z"/>'),
  Repository: glyph('<path d="M8 5l-5 7 5 7M16 5l5 7-5 7"/>'),
  Exit: glyph('<path d="M10 4H5v16h5"/><path d="M14 8l4 4-4 4M18 12H9"/>'),
}

let home: boolean | undefined
let listening = false
let changed: ((home: boolean) => void) | undefined

function applyHome(): void {
  const frame = document.getElementById('app-frame')
  const was = frame?.classList.contains('is-home')
  frame?.classList.toggle('is-home', !!home)
  frame?.querySelector('.nv-home')?.setAttribute('aria-pressed', String(!!home))
  if (frame && was !== !!home) changed?.(!!home)
}

export function isOrionHome(): boolean {
  return !!home
}

/** Leave or enter Home from code: a shortcut or an action that opens a page. */
export function setOrionHome(value: boolean): void {
  if (home === value) return
  home = value
  applyHome()
}

/** Home shows the banner and the overview cards. Opening any page leaves it. */
export function initOrionHome(startHome: boolean, onChange?: (home: boolean) => void): void {
  home ??= startHome
  changed = onChange
  applyHome()
  const planet = document.getElementById('orion-planet')
  // The planet sits at the left of the banner, clear of the wordmark.
  if (planet instanceof HTMLCanvasElement) startOrionPlanet(planet, { x: 0.17, y: 0.5, r: 0.33 })
  if (listening) return
  listening = true
  // The launcher goes still while the game runs: see resting.rs.
  void import('@tauri-apps/api/event')
    .then(({ listen }) => Promise.all([
      listen<boolean>('orion-quiet', ({ payload }) => {
        document.documentElement.classList.toggle('orion-quiet', payload)
        if (!payload) window.dispatchEvent(new Event('orion-wake'))
      }),
      // A minimised window is not reported as hidden to the page: main.rs says so.
      listen<boolean>('orion-away', ({ payload }) => {
        document.documentElement.classList.toggle('orion-away', payload)
        if (!payload) window.dispatchEvent(new Event('orion-wake'))
      }),
    ]))
    .catch(() => {})
  document.addEventListener('click', event => {
    const target = event.target instanceof Element ? event.target : null
    if (!target) return
    if (target.closest('.nv-home')) home = true
    else if (target.closest('[data-tab], [data-sub], [data-jump-settings], [data-leave-home], [data-action="rail-status"], .launch-notices button, .notice button')) home = false
    else return
    applyHome()
  }, true)
}
