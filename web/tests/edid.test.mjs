import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import ts from 'typescript'

async function load(name) {
  const src = readFileSync(new URL('../src/lib/' + name + '.ts', import.meta.url), 'utf8')
  const {outputText} = ts.transpileModule(src, { compilerOptions: {module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022} })
  return import('data:text/javascript;base64,' + Buffer.from(outputText).toString('base64'))
}
const {parseEdid} = await load('edid')
const {edidPresets} = await load('edidPresets')

test('all built-ins survive binary export, whitespace and case changes', () => {
  for (const {hex} of edidPresets) {
    const info = parseEdid(hex.toUpperCase().match(/../g).join(' \n'))
    assert.equal(Buffer.from(info.bytes).toString('hex'),hex)
    assert.ok(info.timing)
  }
  assert.equal(parseEdid(edidPresets[3].hex).timing,'3840 × 2160 · 60 Hz')
})
test('reject invalid headers, length and corruption in either block', () => {
  const {hex} = edidPresets[0]
  for (const input of ['', '00'.repeat(256),hex.slice(2), 'ff'+hex.slice(2),hex.slice(0,300)+'ee'+hex.slice(302)]) {
    assert.equal(parseEdid(input),null)
  }
})

test('saving a custom preset does not write hardware, applying targets the opened card, restore sends empty EDID', async () => {
  const {compileScript, parse} = await import('vue/compiler-sfc')
  const vue = await import('vue')
  const filename = 'EdidSettings.vue'
  const source = readFileSync(new URL('../src/components/' + filename, import.meta.url), 'utf8')
  const script = compileScript(parse(source, {filename}).descriptor, {id:'edid'})
  const {outputText} = ts.transpileModule(script.content, {
    compilerOptions: {module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022},
  })
  const writes = []
  const current = edidPresets[0].hex
  const request = async (url, opts) => {
    if (url.startsWith('/video/edid?')) {
      assert.equal(url, '/video/edid?device=%2Fdev%2Fvideo3')
      return {current, original:current, key:'usb-port', session:'boot:3', presets:{}}
    }
    const body = JSON.parse(opts.body)
    if (url.endsWith('/presets')) return {[body.name]:body.hex}
    writes.push(body)
    return body.hex || current
  }
  const deps = {
    vue: {...vue, useModel: () => vue.ref(false), onMounted: () => {}},
    'vue-i18n': {useI18n: () => ({t:k => k})},
    'vue-sonner': {toast:{success:()=>{}}},
    '@/api/request': {request},
    '@/lib/edid': {parseEdid},
    '@/lib/edidPresets': {edidPresets},
  }
  const exports = {}
  new Function('require', 'exports', outputText)(id => deps[id] ?? {}, exports)
  const panel = exports.default.setup({device:{path:'/dev/video3',edid_model:'MS2109'}}, {expose(){}})
  await panel.refresh()
  assert.ok(panel.builtins.value.every(p => !p.id.includes('4k')))
  const next = edidPresets[4].hex
  panel.begin('add')
  panel.draft.value = next
  panel.name.value = 'My monitor'
  await panel.savePreset()
  assert.equal(panel.hex.value,next)
  assert.equal(writes.length,0)
  panel.begin('rename')
  assert.equal(panel.duplicateName.value, false)
  assert.equal(panel.invalidName.value, true)
  panel.edit.value = null
  await panel.apply()
  assert.deepEqual(writes[0],{device:'/dev/video3', key:'usb-port', session:'boot:3', expected:current, hex:next})
  panel.selected.value = 'default'
  await panel.apply()
  assert.equal(writes[1].hex,'')
  assert.equal(writes[1].expected,next)
  assert.equal(panel.data.value.current,current)
})

test('combine base and CTA timings without duplicate rates', () => {
  const info = parseEdid(edidPresets[3].hex)
  const rates = resolution => info.resolutions.find(m => m.resolution === resolution)?.rates
  assert.deepEqual(rates('3840×2160'), [24, 25, 30, 50, 60])
  assert.deepEqual(rates('2560×1440'), [59.95])
  assert.deepEqual(rates('1920×1080'), [24, 25, 30, 50, 60])
  assert.deepEqual(info.audioFormats, [{codec:'LPCM', channels:2, khz:[32,44.1,48], bits:[16,20,24]}])
  assert.deepEqual(info.hdrFormats, [])
  assert.equal(parseEdid(edidPresets[0].hex).audioFormats.length, 0)
})

function withCta(blocks) {
  const b = parseEdid(edidPresets[0].hex).bytes
  b.fill(0,128)
  b.set([2, 3, 4 + blocks.length, 0, ...blocks],128)
  b[255] = -b.slice(128).reduce((a,c) => a+c)
  return parseEdid(Buffer.from(b).toString('hex'))
}

test('decode native VIC, chroma-limited UHD, HDR EOTFs and multiple audio descriptors', () => {
  const info = withCta([
    0x41, 0x90, 0xe3, 14, 96, 97,
    0xe3, 6, 12, 1,
    0x26, 9, 7, 5, 0x15, 0x14, 0x50,
  ])
  assert.deepEqual(info.resolutions.find(m => m.resolution === '3840×2160 · 4:2:0')?.rates,[50,60])
  assert.ok(!info.resolutions.some(m => m.resolution === '3840×2160'))
  assert.deepEqual(info.hdrFormats,['PQ (ST 2084)','HLG','Static Metadata Type 1'])
  assert.deepEqual(info.audioFormats[0].bits,[16,24])
  assert.deepEqual(info.audioFormats[1],{codec:'AC-3',channels:6,khz:[48,96],bits:[]})
  assert.equal(withCta([0xe3, 6, 12]),null)
})
