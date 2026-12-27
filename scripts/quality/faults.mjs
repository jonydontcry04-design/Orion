// Do the tests notice a fault? It plants one at a time in a copy of the last commit and runs the tests.
//   node scripts/quality/faults.mjs larp-core larp-pipeline [-- extra cargo-mutants options]
// Slow: minutes per small crate, and far too long for the graphics one (give it one file with
// `-- -f path`). A fault no test sees is a question, not a bug: some change nothing that matters.
import { spawnSync } from 'node:child_process'
import { cpSync, mkdtempSync, mkdirSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { repo, tool } from './get-tools.mjs'

const cut = process.argv.indexOf('--'), extra = cut < 0 ? [] : process.argv.slice(cut + 1)
const crates = process.argv.slice(2, cut < 0 ? undefined : cut)
if (!crates.length || crates.some(c => !/^larp[\w-]*$/.test(c))) throw Error('Name one or more crates, such as larp-core')
// Outside the project: the engine refuses to keep its data inside a checkout, and so do its tests.
const out = mkdtempSync(join(tmpdir(), 'orion-faults-')), source = join(out, 'source'), kept = join(repo, 'target', 'quality', 'faults')
mkdirSync(source, { recursive: true })
const run = (program, args, options) => { const r = spawnSync(program, args, { stdio: 'inherit', ...options }); if (r.error) throw r.error; return r.status }
// A copy of the commit: the working tree is never touched, and holds links Windows will not copy.
if (run('git', ['archive', '--format=tar', '-o', join(out, 'source.tar'), 'HEAD'], { cwd: repo })) throw Error('git archive failed')
const tar = process.platform === 'win32' ? join(process.env.SystemRoot, 'System32', 'tar.exe') : 'tar'
if (run(tar, ['-xf', join(out, 'source.tar'), '-C', source])) throw Error('The copy could not be unpacked')
try {
  process.exitCode = run(await tool('cargo-mutants'), ['mutants', ...crates.flatMap(c => ['-p', c]), '-j', '3', '--timeout', '20', '-o', out, ...extra],
    { cwd: source, env: { ...process.env, TMP: out, TEMP: out, TMPDIR: out, CARGO_INCREMENTAL: '0', CARGO_PROFILE_TEST_DEBUG: '0' } })
  rmSync(kept, { recursive: true, force: true })
  cpSync(join(out, 'mutants.out'), kept, { recursive: true })
  console.log('Report: target/quality/faults')
} finally { rmSync(out, { recursive: true, force: true }) }
