import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import vm from 'node:vm'
import ts from 'typescript'

function load(name) {
  const source = readFileSync(new URL('../src/' + name.slice(2) + '.ts', import.meta.url), 'utf8')
  const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } })
  const context = { exports: {}, require: load }
  vm.runInNewContext(outputText, context)
  return context.exports
}
const { buildKeySequence, analyzeText } = load('@/lib/charToHid')
const { encodeKeyboardBatch } = load('@/types/hid')

test('every pasted character ends with all modifiers released before the next batch', () => {
  for (const os of ['windows', 'linux', 'macos']) {
    let modifiers = 0
    for (const char of '中文你好A!a') {
      const report = new Uint8Array(encodeKeyboardBatch(buildKeySequence(char, os)))
      assert.equal(report[0], 5)
      assert.equal(report.length, 2 + 3 * report[1])
      for (let i = 2; i < report.length; i += 3) {
        const [up, key, flags] = report.slice(i, i + 3)
        if (key >= 0xe0 && key <= 0xe7) {
          const bit = 1 << (key - 0xe0)
          modifiers = up ? modifiers & ~bit : modifiers | bit
        } else {
          modifiers = flags
        }
      }
      assert.equal(modifiers, 0, os + ' ' + char)
    }
  }
})

test('non-BMP characters count once and require Linux Unicode input', () => {
  assert.equal(analyzeText('中😀', 'windows').total, 2)
  assert.equal(buildKeySequence('😀', 'macos'), null)
  assert.equal(buildKeySequence('😀', 'windows'), null)
  assert.ok(buildKeySequence('😀', 'linux'))
  assert.equal(buildKeySequence('中', 'none'), null)
})

test('Windows enters U+4E2D with Alt held across keypad plus, 4, E, 2 and D', () => {
  const bytes = new Uint8Array(encodeKeyboardBatch(buildKeySequence('中', 'windows')))
  assert.deepEqual(Array.from(bytes), [
    5, 12, 0, 0xe2, 4,
    0, 0x57, 4, 1, 0x57, 4,
    0, 0x5c, 4, 1, 0x5c, 4,
    0, 0x08, 4, 1, 0x08, 4,
    0, 0x5a, 4, 1, 0x5a, 4,
    0, 0x07, 4, 1, 0x07, 4,
    1, 0xe2, 0,
  ])
})

test('paste counts skipped occurrences but lists each character only once', () => {
  assert.deepEqual(structuredClone(analyzeText('A中😀中', 'none')), {
    total: 4,
    typable: 1,
    untypable: 3,
    untypableChars: ['中', '😀'],
  })
  assert.equal(analyzeText('中文😀', 'none').typable, 0)
})
