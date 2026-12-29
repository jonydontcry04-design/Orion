// The gauges on Home: what Windows says the PC is doing now (see live.rs). They read every
// two seconds, only while Home is on screen. A figure Windows does not give shows a dash.
import { invoke } from '@tauri-apps/api/core'
import { artIcon, type ArtIcon } from './art'
import { getLanguage, t } from './i18n'
import { el } from './render'

type Live = { cpu: number | null; ramUsed: number | null; ramTotal: number | null; gpu: number | null; vramUsed: number | null; vramTotal: number | null }
type Level = 'calm' | 'warning' | 'critical' | 'none'

const RING = 2 * Math.PI * 26
const gauges: [id: string, name: string, icon: ArtIcon][] = [['gpu', 'GPU', 'gpu'], ['vram', 'VRAM', 'vram'], ['cpu', 'CPU', 'cpu'], ['ram', 'RAM', 'ram']]

/** Memory is a warning from 85 % and critical from 95 %. A busy processor is not a fault. */
export function memoryLevel(percent: number | null): Level {
  return percent === null ? 'none' : percent >= 95 ? 'critical' : percent >= 85 ? 'warning' : 'calm'
}

export function share(used: number | null, total: number | null): number | null {
  return used === null || !total ? null : Math.min(100, 100 * used / total)
}

export function liveView(): string {
  return `<section class="home-live" id="home-live" aria-label="${t('This PC right now')}">${gauges.map(([id, name, icon]) =>
    `<div class="gauge" id="gauge-${id}" data-level="none">
      <svg viewBox="0 0 64 64" aria-hidden="true"><circle class="g-track" cx="32" cy="32" r="26"/><circle class="g-value" cx="32" cy="32" r="26" stroke-dasharray="0 ${RING.toFixed(2)}"/></svg>
      ${artIcon(icon)}
      <p><span>${name}</span><b dir="ltr">–</b><small></small></p>
    </div>`).join('')}</section>`
}

function draw(id: string, percent: number | null, level: Level, note: string): void {
  const gauge = el('gauge-' + id)
  if (!gauge) return
  gauge.dataset.level = level
  gauge.querySelector('.g-value')!.setAttribute('stroke-dasharray', `${(RING * (percent ?? 0) / 100).toFixed(2)} ${RING.toFixed(2)}`)
  gauge.querySelector('b')!.textContent = percent === null ? '–' : `${Math.round(percent)} %`
  gauge.querySelector('small')!.textContent = note
}

function paint(live: Live): void {
  const number = (bytes: number) => (bytes / 2 ** 30).toLocaleString(getLanguage(), { minimumFractionDigits: 1, maximumFractionDigits: 1 })
  const memory = (id: string, used: number | null, total: number | null) => {
    const percent = share(used, total)
    draw(id, percent, memoryLevel(percent), used === null || !total ? t('No reading') : t('{0} of {1} GB', number(used), number(total)))
  }
  draw('gpu', live.gpu, live.gpu === null ? 'none' : 'calm', live.gpu === null ? t('No reading') : t('In use'))
  draw('cpu', live.cpu, live.cpu === null ? 'none' : 'calm', live.cpu === null ? t('No reading') : t('In use'))
  memory('vram', live.vramUsed, live.vramTotal)
  memory('ram', live.ramUsed, live.ramTotal)
}

let timer = 0
async function read(): Promise<void> {
  const root = document.documentElement.classList
  const shown = el('home-live')?.offsetParent && !document.hidden && !root.contains('orion-quiet') && !root.contains('orion-away')
  if (!shown) {
    timer = 0
    return
  }
  const live = await invoke<Live | null>('live_usage').catch(() => null)
  if (live) paint(live)
  timer = window.setTimeout(read, 2000)
}

/** Start reading, unless it reads already. It stops by itself when Home leaves the screen. */
export function startLive(): void {
  if (timer) return
  timer = window.setTimeout(read, 60)
}
window.addEventListener('orion-wake', startLive)
document.addEventListener('visibilitychange', startLive)
