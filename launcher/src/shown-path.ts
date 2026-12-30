/** A path as shown on screen, without the account name. For display only: actions keep the real path. */
export function shownPath(path: string): string {
  return path
    .replace(/^(?:\\\\\?\\)?[a-z]:[\\/]+users[\\/]+[^\\/]+(?=[\\/]|$)/i, '%USERPROFILE%')
    .replace(/^\/(?:home|Users)\/[^/]+(?=\/|$)/, '~')
}
