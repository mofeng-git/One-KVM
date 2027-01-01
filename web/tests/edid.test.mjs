import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import vm from 'node:vm'
import ts from 'typescript'

const source = readFileSync(new URL('../src/lib/edid.ts', import.meta.url), 'utf8')
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
})
const exports = {}
vm.runInNewContext(outputText, { exports })
const { validEdid, edidSummary } = exports
const editor = readFileSync(new URL('../public/edid.html', import.meta.url), 'utf8')
const script = editor.split('<script>')[1].split('</script>')[0]

function studio() {
  const elements = new Map()
  function element(id) {
    if (!elements.has(id)) {
      elements.set(id, {
        value: '', checked: true, hidden: false, disabled: false,
        checkValidity: () => true, add() {}, replaceChildren() {}, setAttribute() {},
      })
    }
    return elements.get(id)
  }
  element('preferred').value = '16'
  const context = vm.createContext({
    document: { getElementById: element, createElement: () => element('button') },
    TextEncoder, DataView, Uint8Array, Option: class {}, location: { hash: '' },
  })
  vm.runInContext(script, context)
  return { element, run: expr => vm.runInContext(expr, context), bytes: () => Array.from(vm.runInContext('current', context)) }
}

test('editor presets export two valid EDID blocks with a matching preferred mode', () => {
  const { element, bytes } = studio()
  for (const [vic, timing] of [
    [16, '1920 × 1080 · 60 Hz'], [4, '1280 × 720 · 60 Hz'], [34, '1920 × 1080 · 30 Hz'],
    [31, '1920 × 1080 · 50 Hz'], [19, '1280 × 720 · 50 Hz'],
  ]) {
    element('preferred').value = String(vic)
    element('preferred').onchange()
    assert.ok(validEdid(bytes()))
    assert.equal(bytes()[133], vic | 128)
    assert.equal(edidSummary(bytes()).timing, timing)
  }
  element('audio').checked = false
  element('audio').oninput()
  assert.equal(bytes()[131] & 64, 0)
  assert.ok(validEdid(bytes()))
})

test('reject truncation and corrupt checksums, preserve extension bytes when renaming', () => {
  const { element, bytes, run } = studio()
  const original = bytes()
  assert.equal(validEdid(original.slice(0, 128)), false)
  for (const index of [0, 35, 126, 127, 160, 255]) {
    const data = original.slice()
    data[index] ^= 1
    assert.equal(validEdid(data), false)
  }
  run('load(current)')
  assert.deepEqual(bytes(), original)
  element('name').value = 'Rack 01'
  element('name').oninput()
  assert.equal(edidSummary(bytes()).name, 'Rack 01')
  assert.deepEqual(bytes().slice(128), original.slice(128))
  assert.ok(validEdid(bytes()))
  element('reset').onclick()
  assert.deepEqual(bytes(), original)
})
