// Fetches the pinned analysis tools into target/tools/quality. Nothing is installed system-wide,
// PATH is not changed, and a file whose SHA-256 is not the recorded one is never unpacked.
import { createHash } from 'node:crypto'
import { spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

export const repo = join(dirname(fileURLToPath(import.meta.url)), '..', '..')
export const tools = JSON.parse(readFileSync(new URL('./tools.json', import.meta.url), 'utf8'))
export const sha256 = data => createHash('sha256').update(data).digest('hex')

const find = (folder, name) => readdirSync(folder, { recursive: true, withFileTypes: true })
  .filter(e => e.isFile() && e.name === name).map(e => join(e.parentPath, e.name))[0]

export async function tool(name, root = join(repo, 'target', 'tools', 'quality'), download = fetch) {
  const pin = tools[name]
  if (!pin) throw Error(`Unknown tool ${name}`)
  const folder = join(root, `${name}-${pin.version}`)
  if (existsSync(folder)) {
    const exe = find(folder, pin.exe)
    if (exe) return exe
  }
  const answer = await download(pin.url)
  if (!answer.ok) throw Error(`${name}: download failed with ${answer.status}`)
  const data = Buffer.from(await answer.arrayBuffer())
  if (sha256(data) !== pin.sha256) throw Error(`${name}: the download is not the recorded file. Nothing was kept.`)
  const staging = `${folder}.part-${process.pid}`
  mkdirSync(staging, { recursive: true })
  try {
    const archive = pin.url.split('/').at(-1)
    writeFileSync(join(staging, archive), data)
    // Windows ships bsdtar, which reads both zip and tar.gz.
    const tar = process.platform === 'win32' ? join(process.env.SystemRoot, 'System32', 'tar.exe') : 'tar'
    const out = spawnSync(tar, ['-xf', archive], { cwd: staging, encoding: 'utf8' })
    if (out.status !== 0) throw Error(`${name}: could not unpack. ${out.stderr}`)
    rmSync(join(staging, archive))
    if (!find(staging, pin.exe)) throw Error(`${name}: the archive has no ${pin.exe}`)
    rmSync(folder, { recursive: true, force: true })
    renameSync(staging, folder)
  } finally { rmSync(staging, { recursive: true, force: true }) }
  return find(folder, pin.exe)
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  for (const name of Object.keys(tools)) console.log(name, tools[name].version, await tool(name))
}
