// The icon family drawn in Photoshop: one strip, one grid, one stroke. It is used as a
// mask, so an icon takes the colour of the text beside it in every palette.
const names = ['home', 'settings', 'saves', 'mods', 'system', 'code', 'heart', 'exit', 'gpu', 'cpu', 'ram', 'vram',
  'fps', 'warning', 'critical', 'ok', 'info', 'heat', 'shaders', 'rays', 'paths', 'upscale', 'frames', 'profile',
  'folder', 'refresh', 'clock', 'bell', 'display', 'pad', 'keyboard', 'advanced', 'speed', 'play', 'image', 'planet'] as const
export type ArtIcon = typeof names[number]

export function artIcon(name: ArtIcon, cls = ''): string {
  const at = names.indexOf(name)
  const x = (at % 12) / 11 * 100
  const y = Math.floor(at / 12) / 2 * 100
  return `<i class="art-ic${cls ? ' ' + cls : ''}" style="--ix:${x.toFixed(3)}%;--iy:${y}%" aria-hidden="true"></i>`
}
