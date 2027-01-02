<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ClipboardPaste, Download, Loader2, Plus, RefreshCw } from 'lucide-vue-next'
import { toast } from 'vue-sonner'
import { configApi, type VideoDevice, type VideoInputStatus } from '@/api'
import { formatFpsValue } from '@/lib/fps'
import { request } from '@/api/request'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { edidPresets } from '@/lib/edidPresets'
import { parseEdid } from '@/lib/edid'
import { SelectGroup, SelectLabel } from 'reka-ui'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Textarea } from '@/components/ui/textarea'
import EdidDetails from './EdidDetails.vue'

const { t } = useI18n()
const props = defineProps<{ device: VideoDevice }>()
const saving = defineModel<boolean>('saving', { required: true })
type Presets = Record<string, string>
type Details = { current: string, original: string, presets: Presets, key: string, session: string }
const data = ref<Details>()
const loading = ref(false)
const signal = ref<VideoInputStatus>()
async function readSignal() {
  if (props.device.control_mode === 'source_following') {
    signal.value = await configApi.getVideoInputStatus(props.device.path).catch(() => undefined)
  }
}
const error = ref('')
const selected = ref('current')
const edit = ref<'add' | 'rename' | 'delete' | null>(null)
const name = ref('')
const draft = ref('')
const endpoint = '/video/edid'
const builtins = computed(() => edidPresets.filter(p =>
  (!p.bridgeKind || p.bridgeKind === props.device.bridge_kind) &&
  !(props.device.edid_model === 'MS2109' && ['one-kvm-2k','one-kvm-4k'].includes(p.id))))
const customNames = computed(() => Object.keys(data.value?.presets ?? {}))
const custom = computed(() => selected.value.startsWith('user:') ? selected.value.slice(5) : '')
const hex = computed(() => {
  if (!data.value) return ''
  if (selected.value === 'current') return data.value.current
  if (selected.value === 'backup') return data.value.original
  if (custom.value) return data.value.presets[custom.value] ?? ''
  return builtins.value.find(p => p.id === selected.value)?.hex ?? ''
})
const currentInfo = computed(() => data.value && parseEdid(data.value.current))
const preview = computed(() => {
  const value = edit.value === 'add' ? draft.value : hex.value
  return value === data.value?.current ? currentInfo.value : parseEdid(value)
})
const active = computed(() => {
  const d = data.value
  if (!d) return ''
  return builtins.value.find(p => p.hex === d.current)?.name.replace(' (RK3588)', '')
    ?? customNames.value.find(k => d.presets[k] === d.current)
    ?? (currentInfo.value?.monitor || t('common.unknown'))
})
const presetName = computed(() => name.value.trim())
const unchangedName = computed(() => edit.value === 'rename' && presetName.value === custom.value)
const duplicateName = computed(() => !unchangedName.value && customNames.value.includes(presetName.value))
const invalidName = computed(() => !presetName.value || unchangedName.value || duplicateName.value)

async function refresh() {
  loading.value = true
  error.value = ''
  try {
    data.value = await request<Details>(endpoint + '?device=' + encodeURIComponent(props.device.path), {}, { toastOnError: false })
    await readSignal()
    selected.value = 'current'
    edit.value = null
  } catch (e) { error.value = String(e) }
  finally { loading.value = false }
}
onMounted(refresh)

function begin(action: NonNullable<typeof edit.value>) {
  edit.value = action
  draft.value = ''
  name.value = action === 'add' ? '' : custom.value
}
function download() {
  if (!preview.value) return
  const a = document.createElement('a')
  a.href = URL.createObjectURL(new Blob([preview.value.bytes]))
  a.download = (custom.value || preview.value.monitor || 'EDID') + '.bin'
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 1000)
}
async function savePreset() {
  if (!data.value || !edit.value || saving.value) return
  const action = edit.value
  const next = presetName.value
  const body = action === 'add' ? { action, name: next, hex: preview.value?.hex }
    : action === 'rename' ? { action, name: custom.value, new_name: next }
      : { action, name: custom.value }
  saving.value = true
  try {
    data.value.presets = await request<Presets>(endpoint + '/presets', { method: 'PUT', body: JSON.stringify(body) })
    selected.value = action === 'delete' ? 'current' : 'user:' + next
    edit.value = null
    toast.success(t('edid.librarySaved'))
  } catch { /* Request layer displays the error. */ }
  finally { saving.value = false }
}
async function apply() {
  if (!data.value || saving.value || (!hex.value && selected.value !== 'default')) return
  saving.value = true
  const { key, session, current } = data.value
  try {
    const body = { device: props.device.path, key, session, expected: current, hex: hex.value }
    data.value.current = await request<string>(endpoint, { method: 'PUT', body: JSON.stringify(body) })
    selected.value = 'current'
    toast.success(t('edid.applied'))
    signal.value = undefined
    await readSignal()
  } catch { await refresh() }
  finally { saving.value = false }
}
</script>

<template>
  <div v-if="loading" class="flex items-center justify-center gap-2 py-6 text-sm" role="status">
    <Loader2 class="size-4 animate-spin" />{{ t('edid.reading') }}
  </div>
  <div v-else-if="error" class="space-y-3 text-sm">
    <p role="alert" class="text-destructive wrap-anywhere">{{ error }}</p>
    <Button variant="outline" size="sm" @click="refresh">{{ t('common.retry') }}</Button>
  </div>
  <fieldset v-else-if="data" :disabled="saving" class="min-w-0 space-y-3 text-sm">
    <template v-if="!edit">
      <div class="flex items-center gap-2 rounded-lg bg-muted/55 px-3 py-2.5">
        <dl class="grid min-w-0 flex-1 grid-cols-[max-content_minmax(0,1fr)] items-baseline gap-x-4 gap-y-1.5 text-[13px] leading-5">
          <dt class="text-muted-foreground">{{ t('edid.active') }}</dt>
          <dd class="wrap-anywhere font-medium">{{ active }}</dd>
          <template v-if="signal">
            <dt class="text-muted-foreground">{{ t('edid.signal') }}</dt>
            <dd v-if="signal.state === 'locked'" class="font-medium tabular-nums">
              {{ signal.width }} × {{ signal.height }}<template v-if="signal.fps"> · {{ formatFpsValue(signal.fps) }} Hz</template>
            </dd>
            <dd v-else>{{ signal.state === 'no_signal' ? t('videoInput.noSignal') : t('common.unknown') }}</dd>
          </template>
        </dl>
        <Button variant="ghost" size="icon-sm" :aria-label="t('common.refresh')" @click="refresh"><RefreshCw /></Button>
      </div>
      <div class="space-y-1.5">
        <div class="flex items-center justify-between">
          <label for="edid-choice" class="font-medium">{{ t('edid.preset') }}</label>
          <Button variant="ghost" size="sm" @click="begin('add')"><Plus />{{ t('edid.add') }}</Button>
        </div>
        <Select v-model="selected" :disabled="saving">
          <SelectTrigger id="edid-choice" class="w-full min-w-0">
            <SelectValue class="min-w-0 truncate" />
          </SelectTrigger>
          <SelectContent class="max-h-[min(22rem,var(--reka-select-content-available-height))] w-(--reka-select-trigger-width)">
            <SelectItem value="current">{{ t('edid.current') }}</SelectItem>
            <SelectItem value="default">{{ t('edid.default') }}</SelectItem>
            <SelectItem v-if="data.original !== data.current" value="backup">{{ t('edid.backup') }}</SelectItem>
            <SelectGroup>
              <SelectLabel class="mt-1 border-t px-2 pt-2 pb-1 text-xs text-muted-foreground">{{ t('edid.builtins') }}</SelectLabel>
              <SelectItem v-for="p in builtins" :key="p.id" :value="p.id">{{ p.name }}</SelectItem>
            </SelectGroup>
            <SelectGroup v-if="customNames.length">
              <SelectLabel class="mt-1 border-t px-2 pt-2 pb-1 text-xs text-muted-foreground">{{ t('edid.mine') }}</SelectLabel>
              <SelectItem v-for="key in customNames" :key="key" :value="'user:' + key" class="wrap-anywhere">{{ key }}</SelectItem>
            </SelectGroup>
          </SelectContent>
        </Select>
      </div>
    </template>
    <template v-else>
      <p class="wrap-anywhere font-medium">{{ edit === 'delete' ? t('edid.remove', {name:custom}) : edit === 'rename' ? t('edid.rename') : t('edid.add') }}</p>
      <Input v-if="edit !== 'delete'" v-model="name" maxlength="64" :placeholder="t('edid.name')" :aria-label="t('edid.name')" />
      <p v-if="edit !== 'delete' && duplicateName" class="text-xs text-destructive">{{ t('edid.duplicate') }}</p>
      <div v-if="edit === 'add'" class="space-y-2">
        <div class="flex items-center justify-between gap-2">
          <label for="edid-hex" class="text-xs font-medium text-muted-foreground">EDID HEX</label>
          <Button size="xs" variant="ghost" @click="draft = data.current"><ClipboardPaste />{{ t('edid.fill') }}</Button>
        </div>
        <Textarea id="edid-hex" v-model="draft" :placeholder="t('edid.hex')" :aria-invalid="!!draft && !preview"
          spellcheck="false" autocapitalize="off" autocomplete="off"
          class="h-[5rem] resize-y field-sizing-fixed break-all font-mono text-xs leading-5 md:text-xs" />
        <p v-if="draft && !preview" role="alert" class="text-xs text-destructive">{{ t('edid.invalid') }}</p>
      </div>
    </template>
    <EdidDetails v-if="preview && (!edit || edit === 'add')" :info="preview" />
    <div v-if="edit" class="flex justify-end gap-2">
      <Button variant="outline" @click="edit = null">{{ t('common.cancel') }}</Button>
      <Button :disabled="edit !== 'delete' && (invalidName || (edit === 'add' && !preview))"
        :variant="edit === 'delete' ? 'destructive' : 'default'" @click="savePreset">
        {{ t(edit === 'delete' ? 'common.delete' : 'common.save') }}
      </Button>
    </div>
    <template v-else>
      <p class="text-xs leading-5 text-muted-foreground">{{ t(device.edid_model ? 'edid.usbHint' : 'edid.rkHint') }}</p>
      <div class="flex flex-wrap items-center justify-end gap-2">
        <div v-if="hex" class="mr-auto flex items-center gap-1">
          <Button variant="outline" size="sm" :disabled="!preview" @click="download"><Download />BIN</Button>
          <Button v-if="custom" variant="ghost" size="sm" @click="begin('rename')">{{ t('edid.rename') }}</Button>
          <Button v-if="custom" variant="ghost" size="sm" class="text-destructive" @click="begin('delete')">{{ t('common.delete') }}</Button>
        </div>
        <Button :disabled="hex === data.current || (selected !== 'default' && !preview)" @click="apply">
          <Loader2 v-if="saving" class="animate-spin" />{{ t(selected === 'default' ? 'edid.default' : 'edid.apply') }}
        </Button>
      </div>
    </template>
  </fieldset>
</template>
