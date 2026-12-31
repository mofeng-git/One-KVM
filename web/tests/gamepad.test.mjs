import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import vm from 'node:vm'
import ts from 'typescript'

function load(name) {
  const source = readFileSync(new URL('../src/' + name.slice(2) + '.ts', import.meta.url), 'utf8')
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  })
  const context = { exports: {}, require: load }
  vm.runInNewContext(outputText, context)
  return context.exports
}

const { buildGamepadReport, neutralGamepadReport } = load('@/lib/gamepad')
const { encodeGamepadReport } = load('@/types/hid')

test('missing axes and small stick drift produce the neutral report', () => {
  const pad = { axes: [0.02, -0.03], buttons: [] }
  const neutral = [0, 0, 0, 128, 128, 128, 128, 0, 0, 8]
  assert.deepEqual([...buildGamepadReport(pad)], neutral)
  assert.deepEqual([...neutralGamepadReport()], neutral)
})

test('gamepad sends 24 buttons, four axes, triggers and a diagonal hat without a USB report ID', () => {
  const buttons = []
  for (const i of [0, 12, 15, 23]) buttons[i] = { pressed: true, value: 1 }
  buttons[6] = { pressed: false, value: 0.25 }
  buttons[7] = { pressed: true, value: 1 }
  const report = buildGamepadReport({ axes: [-1, 1, 0.5, -0.5], buttons })
  assert.deepEqual([...new Uint8Array(encodeGamepadReport(report))], [
    4, 0x81, 0x90, 0x80, 0, 255, 191, 64, 64, 255, 1,
  ])
  for (const size of [9, 11]) assert.throws(() => encodeGamepadReport(new Uint8Array(size)))
})
