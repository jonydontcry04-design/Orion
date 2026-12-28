import { confirmAction } from './confirm'
import { t } from './i18n'
import { barAdvice } from './notifications'
import { renderSetupSteps } from './pages/setup-review'
import { isBusyProcess, tx } from './render'
import { selectTab } from './shell'
import { state } from './state'

const hiddenKey = 'orion.bar-advice.hidden'

function hidden(): boolean {
  try { return localStorage.getItem(hiddenKey) === '1' } catch { return false }
}

/** Asks once per start. Only the player can change it, in the BIOS. */
export async function offerBar(): Promise<void> {
  if (!barAdvice(state.setupChecks) || hidden() || state.firstRunPending) return
  // Never over another question, a start or the game.
  if (isBusyProcess() || state.starting || document.querySelector('dialog[open]')) return
  const answer = confirmAction(t('Turn on Resizable BAR and Above 4G Decoding'), `
    <p>${tx('Your graphics card supports Resizable BAR, but it is off. With it on, the processor reaches all of the card\'s memory. The gain depends on the PC.')}</p>
    ${renderSetupSteps('bar-bios')}
    <label><input type="checkbox" id="bar-advice-hide"> ${tx('Do not show this again')}</label>`,
    t('Open System'), t('Later'))
  const hide = document.querySelector<HTMLInputElement>('#bar-advice-hide')
  const open = await answer
  if (hide?.checked) {
    try { localStorage.setItem(hiddenKey, '1') } catch { /* asks again next time */ }
  }
  if (open) selectTab('Setup', true)
}
