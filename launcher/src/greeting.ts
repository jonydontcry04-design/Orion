// The greeting and the clock of the top bar. No names: the greeting is the same for everyone.

export type GreetingKey = 'Good morning' | 'Good afternoon' | 'Good evening' | 'Welcome back!'

/** The greeting for a local hour. Coming back to the launcher wins over the time of day. */
export function greetingKey(hour: number, returning = false): GreetingKey {
  if (returning) return 'Welcome back!'
  const h = ((Math.floor(hour) % 24) + 24) % 24
  if (h >= 5 && h < 12) return 'Good morning'
  if (h >= 12 && h < 19) return 'Good afternoon'
  return 'Good evening'
}

/** Whether the system writes hours as 1 to 12. Undefined leaves the choice to the language. */
export function prefersHour12(tags: readonly string[] | string | undefined): boolean | undefined {
  try {
    return new Intl.DateTimeFormat(tags as string[] | undefined, { hour: 'numeric' }).resolvedOptions().hour12
  } catch {
    return undefined
  }
}

/** Time and date in the launcher's language, with the system's 12 or 24 hour habit. */
export function clockParts(date: Date, language: string, hour12?: boolean): { time: string; date: string } {
  const pick = (options: Intl.DateTimeFormatOptions) => {
    try {
      return new Intl.DateTimeFormat(language, options).format(date)
    } catch {
      return new Intl.DateTimeFormat('en', options).format(date)
    }
  }
  return {
    time: pick({ hour: 'numeric', minute: '2-digit', ...(hour12 === undefined ? {} : { hour12 }) }),
    date: pick({ day: 'numeric', month: 'short', year: 'numeric' }),
  }
}

/** The wait until the minute changes. Never under a second, so the clock cannot spin. */
export function msToNextMinute(date: Date): number {
  const left = 60_000 - (date.getSeconds() * 1000 + date.getMilliseconds())
  return Math.max(1000, left)
}
