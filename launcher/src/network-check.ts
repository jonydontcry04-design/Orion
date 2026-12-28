import { t } from './i18n'

export interface NetworkTimes {
  sent: number
  received: number
  medianMs: number
  worstMs: number
  jitterMs: number
}

export type NetworkFinding = 'noConnection' | 'localWifi' | 'localCable' | 'routerSilent' | 'routerSparing' | 'providerLoss'
  | 'providerUneven' | 'nameServerSlow' | 'nameServerSilent' | 'sound'

export interface NetworkReport {
  adapter: { medium: 'cable' | 'wifi' | 'other'; linkMbps: number } | null
  router: NetworkTimes | null
  internet: { name: string; times: NetworkTimes }[]
  names: { name: string; times: NetworkTimes }[]
  findings: NetworkFinding[]
}

export interface NetworkRow {
  tone: 'ok' | 'warn' | 'bad' | 'info'
  title: string
  detail: string
}

const FINDINGS: Record<NetworkFinding, [NetworkRow['tone'], () => string]> = {
  noConnection: ['bad', () => t('No connection. Check the cable or Wi-Fi and the router.')],
  localWifi: ['warn', () => t('The Wi-Fi between this PC and the router is slow or uneven. Use a cable, or move closer and use the 5 GHz band.')],
  localCable: ['warn', () => t('The cable link to the router is slow or uneven. Try another cable or router port.')],
  routerSilent: ['info', () => t('The router does not answer, so the local network could not be checked apart.')],
  routerSparing: ['info', () => t('The router leaves some of these requests unanswered, but nothing is lost on the way to the internet. That is normal.')],
  providerLoss: ['warn', () => t('Your network is fine, but answers get lost beyond the router. Your internet provider can check it with these figures.')],
  providerUneven: ['warn', () => t('Your network is fine, but the delay beyond the router varies a lot. Pause downloads and measure again; if it stays, ask your internet provider.')],
  nameServerSlow: ['info', () => t('Your DNS is slower than the public ones. Pages may open late; the ping in games does not change.')],
  nameServerSilent: ['warn', () => t('Your DNS does not answer. Check it in the router or in Windows.')],
  sound: ['ok', () => t('No problems found in the connection.')],
}

function figures(times: NetworkTimes): string {
  if (!times.received) return t('No answer')
  const ms = (value: number) => value.toFixed(value < 10 ? 1 : 0)
  return t('{0} ms, varies {1} ms, {2} of {3} lost', ms(times.medianMs), ms(times.jitterMs), times.sent - times.received, times.sent)
}

/** What was found, in words, then the figures behind it. */
export function networkRows(report: NetworkReport): NetworkRow[] {
  const figure = (title: string, times: NetworkTimes): NetworkRow => ({ tone: 'info', title, detail: figures(times) })
  const rows = report.findings.map((finding): NetworkRow => ({ tone: FINDINGS[finding][0], title: FINDINGS[finding][1](), detail: '' }))
  if (report.router) rows.push(figure(t('Router'), report.router))
  for (const place of report.internet) rows.push(figure(t('Internet ({0})', place.name), place.times))
  for (const place of report.names) rows.push(figure(place.name === 'own' ? t('Your DNS') : t('DNS of {0}', place.name), place.times))
  return rows
}

export function networkLink(report: NetworkReport): string {
  if (!report.adapter?.linkMbps) return ''
  if (report.adapter.medium === 'cable') return t('Cable, {0} Mbps', report.adapter.linkMbps)
  if (report.adapter.medium === 'wifi') return t('Wi-Fi, {0} Mbps', report.adapter.linkMbps)
  return ''
}
