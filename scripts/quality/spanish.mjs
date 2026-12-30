// Lists the texts a user can see that have no Spanish.
//   node scripts/quality/spanish.mjs
// It reads the sources: the pages, the native messages the pages show, the F9 and F10 panels and
// the installer. launcher/tests/spanish.test.mjs fails when it finds one. Give a new text its
// Spanish (locales/es.ts, native-es.ts, es-MX.txt, orion-setup.nsi). Add it to `kept` below
// only if nobody reads it or it is a name.
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs'
import { createRequire, registerHooks } from 'node:module'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const repo = fileURLToPath(new URL('../../', import.meta.url))
const read = path => readFileSync(join(repo, path), 'utf8')
const files = (path, end) => statSync(join(repo, path)).isDirectory()
  ? readdirSync(join(repo, path), { recursive: true }).map(name => `${path}/${name.replaceAll('\\', '/')}`).filter(name => name.endsWith(end))
  : [path]
/** Two words in a row, so that keys, class names and units stay out. */
const phrase = text => /[A-Za-z]{2,}[,.:;)']* \(?[A-Za-z]{2,}/.test(text)

// Texts that stay as they are, by the reason.
const kept = {
  pages: [
    [/^[#.[]|[{}]|=>|^https?:|gl_|vec[23]|\((?:prefers|min|max)-|: ?[\d.-]+px|^M ?[\d.]/, 'selectors, styles, drawings and queries'],
    [/^(?:label|button|input|textarea)(?::|, )|^(?:notice error|btn sm|dot live|disabled title=.*|version-picker .*|save-confirm .*)$/, 'selectors and class names'],
    [/The VIrage Team|Segoe UI|GitHub \/ Forgejo|· Orion …|· GitHub · GPLv3|^VIrage Reference$|^(?:Intel XeSS|MFG[ -]Unlocker(?: DLL)?|DLSS INT8|Proton \(umu\)|· AMD Radeon \(Experimental\))$/, 'names and credits'],
    [/^(?:ORION(?: V…)?|Orion · …|FPS|Esc|bindings\.ini · Enabled = 0|… \(mod-profiles\.json\)|Español \(.*\)|Tiếng Việt)$/, 'names, units, keys and languages'],
    [/^(?:[12] levels? down|ultra (?:quality|performance)|match trigger strength|corners half|contact and sun|d-pad \w+|touchpad click \/ View|COMPILE_LIMIT none 0)$/, 'values of settings, shown through t()'],
    [/^(?:has no matching release stamp|Recommended for$|Matches the recommendation$|Could not be checked \($|Incompatible lighting-tile shaders:$)/, 'what a native message is recognised by'],
    [/^Controller capture stopped:$/, 'the browser console'],
  ],
  native: [
    [/^Library\/Application Support\//, 'a folder of macOS'],
    [/^\\{1,2}(?:Processor Information|GPU Engine|GPU Adapter Memory)\(/, 'names of Windows counters'],
    [/instance\/startup\.rs|platform\/windows\/desktop\.rs/, 'dialogs with their own texts, Spanish among them'],
    [/^(?:program files(?: \(x86\))?|2 levels down|true, false|Ultra (?:quality|performance)|shader cache errors\.|mesh pipeline checks unsupported on this device\.|0\/0 shaders \(.*)$/, 'values and what the core\'s output is read by'],
    [/^(?:Direct3D 12 Agility SDK|NVIDIA (?:DLSS|Reflex|Streamline)|AMD FidelityFX|Intel XeSS|Universal MFG-Unlocker|LarpCity \(AppData\)|RivaTuner Statistics Server|Resizable BAR$)/, 'names'],
    [/^(?:\{action\} failed|: the game said|, CPU-visible VRAM BAR| \(restricted, check Resizable BAR\))/, 'parts of a message native-es.ts has whole'],
    [/^\[Desktop Entry\]|^Set-ItemProperty|platform\/windows\/shortcut\.rs/, 'a command and shortcut names, in Spanish with the older English ones to find them'],
    [/^# /, 'the comments of bindings.ini, in Spanish'],
  ],
  panels: [
    [/overlay\/blend\.rs/, 'shader source and names for the debugger'],
    [/^(?:performance advisor|settings|overlay): |^(?:Could not save the performance overlay mode|could not save mouse and keyboard controls|written to \{\}|at once.*|at the title's frame reset.*|match trigger strength|corners half|contact and sun|, from the next start)$/, 'the log and values shown through their label'],
    [/^(?:invalid step \{index\}|unknown key binding)$/, 'errors no control can cause'],
    [/^ Press Cross or Enter|^Shared GPU memory nearly full, \{\}$/, 'parts of a text es-MX.txt has whole'],
  ],
}

/** The string literals of Rust code outside its tests and comments, with what comes before each. */
export function rustLiterals(source) {
  const found = []
  let at = 0, depth = 0, skip = -1, line = 1, code = ''
  const move = count => { for (let i = at; i < at + count; i++) if (source[i] === '\n') line++; at += count }
  const keep = text => { if (skip < 0) found.push({ text, line, before: code.slice(-90) }); code += '""' }
  while (at < source.length) {
    const c = source[at], rest = source.slice(at, at + 12)
    const comment = rest.startsWith('//') ? '\n' : rest.startsWith('/*') ? '*/' : ''
    if (comment) {
      const end = source.indexOf(comment, at + 2)
      move((end < 0 ? source.length : end + (comment === '\n' ? 0 : 2)) - at)
      continue
    }
    const raw = /\w/.test(source[at - 1] ?? '') ? null : /^b?r(#*)"/.exec(rest)
    if (raw) {
      const start = at + raw[0].length, end = source.indexOf('"' + raw[1], start)
      keep(source.slice(start, end))
      move(end + 1 + raw[1].length - at)
      continue
    }
    if (c === '"') {
      let end = at + 1
      while (source[end] !== '"') end += source[end] === '\\' ? 2 : 1
      keep(source.slice(at + 1, end).replace(/\\\r?\n\s*/g, '')
        .replace(/\\u\{([0-9a-f]+)\}/gi, (_, hex) => String.fromCodePoint(parseInt(hex, 16)))
        .replace(/\\(.)/g, (_, x) => ({ n: '\n', t: '\t', r: '\r', 0: '\0' })[x] ?? x))
      move(end + 1 - at)
      continue
    }
    const char = /^'(?:\\.[^']*|[^\\'])'/.exec(rest)
    if (char) { code += "' '"; move(char[0].length); continue }
    if (c === '{') {
      if (skip < 0 && /#\[(?:cfg\((?:all\()?test[^\]]*|test)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))? )?(?:mod|fn|impl|const|static|struct|enum)[^;{}]*$/.test(code.slice(-400))) skip = depth
      depth++
    } else if (c === '}') {
      depth--
      if (skip === depth) skip = -1
    }
    code += c
    if (code.length > 3000) code = code.slice(-600)
    move(1)
  }
  return found
}

/** What a `format!` text looks like with numbers in place of its values. */
function sample(text) {
  let value = 7
  return text.replaceAll('{{', '\u0001').replaceAll('}}', '\u0002').replace(/\{[^{}]*\}/g, () => String(value++))
    .replaceAll('\u0001', '{').replaceAll('\u0002', '}')
}

async function pages(es) {
  const ts = createRequire(join(repo, 'launcher/package.json'))('typescript')
  const found = []
  const known = text => Object.hasOwn(es, text)
  const check = (where, text, always) => {
    const plain = text.replace(/&\w+;/g, ' ').replace(/\s+/g, ' ').trim()
    if ((always ? /[A-Za-z]{3,}/ : /[A-Za-z]{2,}[,.:;)']* \(?[A-Za-z]{2,}/).test(plain.replaceAll('\0', '')) && !known(plain) && !known(text)) found.push({ where, text: plain.replaceAll('\0', '…') })
  }
  const html = (where, text) => {
    for (const [, value] of text.matchAll(/(?:aria-label|aria-description|title|placeholder|alt)="([^"]*)"/g)) check(where, value, true)
    for (const [, value] of text.replace(/<(style|script)[\s\S]*?<\/\1>/g, '').matchAll(/>([^<>]+)(?=<)/g)) check(where, value, true)
  }
  for (const path of files('launcher/src', '.ts')) {
    if (/\/locales\/|\/native-es\.ts$/.test(path)) continue
    const tree = ts.createSourceFile(path, read(path), ts.ScriptTarget.Latest, true)
    const visit = node => {
      if (ts.isImportDeclaration(node) || ts.isTypeNode(node) || ts.isRegularExpressionLiteral(node)) return
      const where = `${path}:${tree.getLineAndCharacterOfPosition(node.getStart()).line + 1}`
      const text = ts.isTemplateExpression(node) ? node.head.text + node.templateSpans.map(span => '\0' + span.literal.text).join('')
        : ts.isStringLiteralLike(node) ? node.text : undefined
      if (text?.includes('<')) html(where, text)
      else if (text !== undefined) check(where, text, false)
      ts.forEachChild(node, visit)
    }
    visit(tree)
  }
  // The page before any script runs.
  html('launcher/index.html', read('launcher/index.html').replace(/<title>.*?<\/title>/, '').replace('Launcher de juegos', '').replace(/<body>[\s\S]*bs-word[\s\S]*?<\/div>/, ''))
  return found
}

// Not messages: what a call compares, looks for or writes to the log.
const quiet = /(?:e?println!|\w*log!|debug!|info!|warn!|error!|trace!|assert\w*!|panic!|unreachable!|expect|starts_with|ends_with|strip_prefix|strip_suffix|contains|split_once|r?find|r?split|rmatch_indices|ignore =|doc =|user_agent)\(?\s*$/
// The technical report for support and what reads the engine's own output are in English.
const machine = /^launcher\/src-tauri\/src\/(?:diagnostics|budget|process\/(?:crash|evidence))|(?:^|\/)tests?(?:_\w+)?(?:\/|\.rs)/

function native(backendText) {
  const found = []
  for (const path of files('launcher/src-tauri/src', '.rs')) {
    if (machine.test(path)) continue
    for (const { text, line, before } of rustLiterals(read(path))) {
      if (quiet.test(before.trimEnd()) || !phrase(text) || /^\S+\\|^try \{/.test(text)) continue
      if (backendText(sample(text)) === sample(text)) found.push({ where: `${path}:${line}`, text })
    }
  }
  return found
}

/** crates/larp-overlay/src/lang.rs: how a panel text finds its line of es-MX.txt. */
function panelSpanish() {
  const lines = read('crates/larp-overlay/assets/es-MX.txt').split(/\r?\n/).filter(line => !line.startsWith('#') && line.includes(' = ')).map(line => line.split(' = '))
  const exact = new Map(lines.filter(([english]) => !english.includes('{}')))
  const patterns = lines.filter(([english]) => english.includes('{}')).map(([english]) => english.split('{}'))
  const fits = (parts, text) => {
    const last = parts.at(-1)
    if (!text.startsWith(parts[0]) || !text.endsWith(last) || text.length < parts[0].length + last.length) return false
    let rest = text.slice(parts[0].length, text.length - last.length)
    for (const part of parts.slice(1, -1)) {
      const at = rest.indexOf(part)
      if (at < 1) return false
      rest = rest.slice(at + part.length)
    }
    return rest.length > 0
  }
  return function has(text) {
    if (exact.has(text) || !/\p{L}/u.test(text)) return true
    if (text[0] === ' ') return has(text.slice(1))
    if (patterns.some(parts => fits(parts, text))) return true
    const colon = text.indexOf(': ')
    if (colon > 0 && exact.has(text.slice(0, colon))) return true
    if (text.includes(', ') && text.split(', ').some(part => exact.has(part))) return true
    for (let at = text.indexOf('. '); at >= 0; at = text.indexOf('. ', at + 1)) if (has(text.slice(0, at + 1)) && has(text.slice(at + 2))) return true
    return false
  }
}

function panels() {
  const has = panelSpanish(), found = []
  for (const root of ['crates/larp-overlay/src', 'crates/larp-gpu/src/overlay', 'crates/larp-gpu/src/overlay.rs', 'crates/larp-hle/src/settings/menu', 'crates/larp-hle/src/settings/menu.rs', 'crates/larp-game/src/settings']) {
    if (!existsSync(join(repo, root))) continue
    for (const path of files(root, '.rs')) {
      if (/(?:tests?|lang)\.rs$|\/tests?\//.test(path)) continue
      for (const { text, line, before } of rustLiterals(read(path))) {
        if (quiet.test(before.trimEnd()) || /(?:println!|debug!|info!|warn!|error!|trace!|assert\w*!|panic!|expect)\([^()]*$/.test(before) || !phrase(text)) continue
        if (!has(sample(text)) && !has(text)) found.push({ where: `${path}:${line}`, text })
      }
    }
  }
  return found
}

function installer() {
  const path = 'scripts/orion-setup.nsi', source = read(path), found = []
  const spoken = new Set([...source.matchAll(/^LangString (\w+) \$\{LANG_SPANISH\} "/gm)].map(match => match[1]))
  for (const [, name, text] of source.matchAll(/^LangString (\w+) \$\{LANG_ENGLISH\} "(.*)"/gm)) if (!spoken.has(name)) found.push({ where: path, text })
  if (!/MUI_LANGUAGE "Spanish"\r?\n!insertmacro MUI_LANGUAGE/.test(source) || !source.includes('StrCpy $LANGUAGE ${LANG_SPANISH}')) found.push({ where: path, text: 'Spanish is not the language it starts in' })
  // Everything said outside a LangString has to be Spanish already.
  source.split(/\r?\n/).forEach((line, at) => {
    const said = /^\s*(?:MessageBox \S+|DetailPrint|BrandingText|CreateShortCut|VIAddVersionKey "(?:FileDescription|LegalCopyright)")\s+"(.*)"/.exec(line)
    if (said && /\b(?:Setup|Uninstall|Install|the|is|are|not)\b(?!\.exe)/.test(said[1])) found.push({ where: `${path}:${at + 1}`, text: said[1] })
  })
  return found
}

/** Every text without Spanish, by where it is shown. */
export async function audit() {
  registerHooks({
    resolve: (specifier, context, next) => next(
      specifier.startsWith('.') && !/\.\w+$/.test(specifier) && context.parentURL?.includes('/launcher/src/') ? specifier + '.ts' : specifier, context),
  })
  globalThis.document ??= { documentElement: {} }
  const load = path => import(pathToFileURL(join(repo, path)).href)
  const { default: es } = await load('launcher/src/locales/es.ts')
  const { backendText } = await load('launcher/src/backend-text.ts')
  const { setLanguage } = await load('launcher/src/i18n.ts')
  await setLanguage('es', null)
  const all = { pages: await pages(es), native: native(backendText), panels: panels(), installer: installer() }
  for (const [part, rules] of Object.entries(kept)) {
    all[part] = all[part].filter(({ where, text }) => !rules.some(([rule]) => typeof rule === 'string' ? rule === text : rule.test(text) || rule.test(where)))
  }
  return all
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const found = await audit()
  let count = 0
  for (const [part, list] of Object.entries(found)) {
    count += list.length
    console.log(`${part}: ${list.length}`)
    for (const { where, text } of list) console.log(`  ${where}  ${JSON.stringify(text.slice(0, 200))}`)
  }
  process.exitCode = count ? 1 : 0
}
