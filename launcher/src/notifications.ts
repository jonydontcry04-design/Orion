// One list for what the launcher already knows: crashes, setup problems, game file
// warnings, pending runtimes, VRAM fit, updates and its own notices. Pure data, so
// the levels, the order and the unread count can be tested without a window.

export type NotificationLevel = 'info' | 'warning' | 'critical'

/** A button of the existing delegated handlers: an action, a tab or a settings section. */
export interface NotificationAction {
  label: string
  action?: string
  tab?: string
  jump?: string
}

export interface AppNotification {
  id: string
  level: NotificationLevel
  title: string
  detail?: string
  action?: NotificationAction
}

/** What each source reports, already in the player's language. */
export interface NotificationSources {
  crash?: { id: string; title: string; detail?: string; action?: NotificationAction }
  gameFiles?: { title: string; action?: NotificationAction }
  checks?: { id: string; status: 'bad' | 'warn' | 'info'; title: string; detail?: string; action?: NotificationAction }[]
  runtimes?: { title: string; action?: NotificationAction }
  vram?: { verdict: 'tight' | 'over'; title: string; detail?: string; action?: NotificationAction }
  saveError?: { title: string; detail?: string }
  notice?: { text: string; error: boolean; action?: NotificationAction }
  shaders?: { title: string }
  update?: { version: string; title: string; detail?: string; action?: NotificationAction }
}

const rank: Record<NotificationLevel, number> = { critical: 0, warning: 1, info: 2 }

/** Critical first, then warnings, then information. Sources keep their order inside a level. */
export function sortNotifications(items: readonly AppNotification[]): AppNotification[] {
  return items
    .map((item, at) => ({ item, at }))
    .sort((a, b) => rank[a.item.level] - rank[b.item.level] || a.at - b.at)
    .map(({ item }) => item)
}

export function highestLevel(items: readonly AppNotification[]): NotificationLevel | undefined {
  return sortNotifications(items)[0]?.level
}

export function buildNotifications(sources: NotificationSources): AppNotification[] {
  const items: AppNotification[] = []
  const { crash, gameFiles, checks, runtimes, vram, saveError, notice, shaders, update } = sources
  if (crash) items.push({ id: 'crash:' + crash.id, level: 'critical', title: crash.title, detail: crash.detail, action: crash.action })
  if (gameFiles) items.push({ id: 'gamefiles', level: 'critical', title: gameFiles.title, action: gameFiles.action })
  for (const check of checks ?? []) {
    items.push({
      id: 'check:' + check.id, level: check.status === 'bad' ? 'critical' : check.status === 'info' ? 'info' : 'warning',
      title: check.title, detail: check.detail, action: check.action,
    })
  }
  if (runtimes) items.push({ id: 'runtimes', level: 'warning', title: runtimes.title, action: runtimes.action })
  if (vram) items.push({ id: 'vram:' + vram.verdict, level: 'warning', title: vram.title, detail: vram.detail, action: vram.action })
  if (saveError) items.push({ id: 'save-error', level: 'warning', title: saveError.title, detail: saveError.detail })
  if (notice?.text) {
    items.push({
      id: 'notice:' + notice.text, level: notice.error ? 'warning' : 'info',
      title: notice.text, action: notice.action,
    })
  }
  if (shaders) items.push({ id: 'shaders:' + shaders.title, level: 'info', title: shaders.title })
  if (update) items.push({ id: 'update:' + update.version, level: 'info', title: update.title, detail: update.detail, action: update.action })
  // Two sources can describe one thing. The first, more specific entry stays.
  const seen = new Set<string>()
  return sortNotifications(items.filter(item => !seen.has(item.id) && seen.add(item.id)))
}

/** The row that says this PC can have Resizable BAR and has it off. */
export function barAdvice<T extends { id: string; guide?: string | null }>(checks: readonly T[]): T | undefined {
  return checks.find(check => check.id === 'pcie' && check.guide === 'bar-bios')
}

/** The list and which entries the player has seen. Kept in memory for this session only. */
export class NotificationCentre {
  private list: AppNotification[] = []
  private read = new Set<string>()

  get items(): readonly AppNotification[] {
    return this.list
  }

  /** Replace the list. An entry that went away and returns counts as new again. */
  set(items: readonly AppNotification[]): void {
    this.list = sortNotifications(items)
    const present = new Set(this.list.map(item => item.id))
    for (const id of this.read) if (!present.has(id)) this.read.delete(id)
  }

  isUnread(id: string): boolean {
    return this.list.some(item => item.id === id) && !this.read.has(id)
  }

  get unread(): number {
    return this.list.filter(item => !this.read.has(item.id)).length
  }

  /** The level of the dot: the most serious entry not yet seen. */
  get unreadLevel(): NotificationLevel | undefined {
    return highestLevel(this.list.filter(item => !this.read.has(item.id)))
  }

  markAllRead(): void {
    for (const item of this.list) this.read.add(item.id)
  }
}
