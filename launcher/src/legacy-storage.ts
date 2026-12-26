// Preferences saved before the rename used `vodka` key names. Copy each one to
// its new name once, at startup, so a renamed launcher keeps the user's choices.
// The old entries stay in place: an older launcher sharing the folder still reads them.
export function adoptLegacyStorage(storage: Pick<Storage, 'length' | 'key' | 'getItem' | 'setItem'>): number {
  const legacy: string[] = []
  for (let i = 0; i < storage.length; i++) {
    const name = storage.key(i)
    if (name && /^vodka[.-]/.test(name)) legacy.push(name)
  }
  let adopted = 0
  for (const name of legacy) {
    const renamed = 'orion' + name.slice('vodka'.length)
    const value = storage.getItem(name)
    if (value === null || storage.getItem(renamed) !== null) continue
    storage.setItem(renamed, value)
    adopted++
  }
  return adopted
}

try { adoptLegacyStorage(localStorage) } catch { /* storage unavailable: defaults apply */ }
