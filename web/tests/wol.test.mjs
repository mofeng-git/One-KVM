import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import vm from 'node:vm'
import ts from 'typescript'
import * as vue from 'vue'

const source = readFileSync(new URL('../src/composables/useWol.ts', import.meta.url), 'utf8')
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
})

const mac = '02:00:00:00:00:AB'
const other = '02:00:00:00:00:CD'
const flush = () => new Promise(resolve => setImmediate(resolve))

// Run the composable with real Vue watchers, but never send packets from the tests.
function setup(t) {
  const calls = []
  const api = {
    getWolDevices: async () => ({ devices: [] }),
    getWolHistory: async () => ({ history: [] }),
    sendWol: async address => calls.push(['send', address]),
    saveWolDevice: async (...args) => calls.push(['save', ...args]),
    removeWolDevice: async address => calls.push(['remove', address]),
  }
  const targets = {
    loaded: true, items: [],
    wake: async id => calls.push(['wake', id]),
  }
  const modules = {
    vue,
    'vue-i18n': { useI18n: () => ({ t: key => key }) },
    'vue-sonner': { toast: { success() {}, error() {} } },
    '@/api/config': { atxConfigApi: api },
    '@/api/request': { ApiError: class extends Error {} },
    '@/stores/targets': { useTargetsStore: () => targets },
  }
  const exports = {}
  vm.runInNewContext(outputText, { exports, require: key => modules[key] })
  function open() {
    const scope = vue.effectScope()
    t.after(() => scope.stop())
    return { ...scope.run(exports.useWol), close: () => scope.stop() }
  }
  return { api, targets, calls, open, normalizeMac: exports.normalizeMac }
}

test('target names and interfaces take precedence over saved aliases and recent MACs', async t => {
  const { api, targets, calls, open, normalizeMac } = setup(t)
  targets.items = [{ target: { id: 'desktop', name: 'Desktop', wol: { mac: '02-00-00-00-00-ab' } } }]
  api.getWolDevices = async () => ({ devices: [
    { mac_address: mac, alias: 'Old' }, { mac_address: other, alias: 'NAS' },
  ] })
  api.getWolHistory = async () => ({
    history: [mac, other, '1', '2', '3', '4', '5', '6'].map(mac_address => ({ mac_address })),
  })
  const panel = open()
  await flush()
  assert.equal(panel.named.value.size, 2)
  assert.equal(panel.named.value.get(mac).alias, 'Desktop')
  assert.deepEqual(Array.from(panel.recent.value, row => row.mac_address), ['1', '2', '3', '4', '5'])
  await panel.send(normalizeMac(' 0200000000ab '))
  await panel.send(other)
  assert.equal(await panel.changeDevice(mac, 'New'), false)
  targets.wake = async () => { throw new Error('target unavailable') }
  await panel.send(mac)
  assert.equal(panel.named.value.get(mac).savedAlias, 'Old')
  assert.equal(await panel.changeDevice(mac, null), true)
  assert.deepEqual(calls, [['wake', 'desktop'], ['send', other], ['remove', mac]])
})

test('a pending or failed device list blocks edits, but manual wake and retry still work', async t => {
  const { api, calls, open } = setup(t)
  const read = Promise.withResolvers()
  api.getWolDevices = () => read.promise
  const panel = open()
  assert.equal(await panel.changeDevice(mac, 'New'), false)
  read.reject(new Error('offline'))
  await flush()
  assert.equal(panel.deviceState.value, 'failed')
  assert.equal(await panel.changeDevice(mac, null), false)
  await panel.send(mac)
  api.getWolDevices = async () => ({ devices: [] })
  await panel.loadDevices()
  assert.equal(await panel.changeDevice(mac, 'New'), true)
  assert.deepEqual(calls, [['send', mac], ['save', mac, 'New']])
})

test('a reopened panel waits for an in-flight save and reads the updated list', async t => {
  const { api, open } = setup(t)
  const write = Promise.withResolvers()
  api.saveWolDevice = () => write.promise
  const first = open()
  await flush()
  const saving = first.changeDevice(mac, 'NAS')
  first.close()
  const second = open()
  assert.equal(second.canEdit.value, false)
  api.getWolDevices = async () => ({ devices: [{ mac_address: mac, alias: 'NAS' }] })
  write.resolve()
  await saving
  await flush()
  assert.equal(second.named.value.get(mac).alias, 'NAS')
  assert.equal(second.canEdit.value, true)
})

test('target lookup failures never silently switch to the global interface', async t => {
  const { targets, calls, open } = setup(t)
  targets.loaded = false
  targets.load = async () => { throw new Error('offline') }
  const panel = open()
  await flush()
  await panel.send(mac)
  assert.equal(panel.targetState.value, 'failed')
  targets.load = async () => { targets.items = [{ target: { id: 'pc', name: 'PC', wol: { mac } } }] }
  await panel.loadTargets()
  await panel.send(mac)
  assert.deepEqual(calls, [['wake', 'pc']])
})
