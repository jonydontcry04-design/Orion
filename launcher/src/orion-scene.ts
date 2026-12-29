// Orion shell art and home view. The artwork lives in src/assets.
import { artIcon } from './art'
import { startOrionPlanet } from './orion-planet'

export function orionScene(): string {
  return `<div class="orion-scene" aria-hidden="true">
  <img class="orion-planet-still" src="/brand/art/planeta.webp" alt="">
  <canvas class="orion-planet" id="orion-planet"></canvas>
</div>`
}

/** The wordmark of the banner. Decorative: the banner itself is named. */
export function orionLockup(): string {
  return `<div class="orion-home" aria-hidden="true"><img class="orion-home-word" src="/brand/art/palabra.webp" alt="ORION" width="900" height="155"></div>`
}

/** The planet as a still mark, as painted in Photoshop. */
export function orionPlanetMark(size: number, cls = 'brand-mark'): string {
  return `<img class="${cls} planet-mark" width="${size}" height="${Math.round(size * 0.707)}" src="/brand/art/planeta-256.webp" alt="" aria-hidden="true" data-tauri-drag-region>`
}

export const navIcons: Record<string, string> = {
  Home: artIcon('home', 'nv-ic'),
  Settings: artIcon('settings', 'nv-ic'),
  Saves: artIcon('saves', 'nv-ic'),
  Mods: artIcon('mods', 'nv-ic'),
  System: artIcon('system', 'nv-ic'),
  Website: artIcon('planet', 'nv-ic'),
  Community: artIcon('profile', 'nv-ic'),
  Support: artIcon('heart', 'nv-ic'),
  Repository: artIcon('code', 'nv-ic'),
  Exit: artIcon('exit', 'nv-ic'),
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
  if (planet instanceof HTMLCanvasElement) startOrionPlanet(planet, { x: 0.5, y: 0.5, r: 0.3125 })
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
