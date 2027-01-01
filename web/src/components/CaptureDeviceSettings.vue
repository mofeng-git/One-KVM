<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { toast } from 'vue-sonner'
import { AlertTriangle, Download, Gauge, Loader2, Monitor, Upload } from 'lucide-vue-next'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { request } from '@/api/request'
import type { VideoDevice } from '@/api'
import { validEdid, edidSummary } from '@/lib/edid'

const device = defineModel<VideoDevice | null>({ required: true })
const modes = ['standard', 'enhanced', 'extreme'] as const
type Profile = { performance: typeof modes[number], quality: number, edid: number[] | null }
type Details = { key: string, model: string, usb_version: 2 | 3, current: number[] | null, profile: Profile, running: boolean, applied: boolean, error: string | null }
const { t } = useI18n()
const data = ref<Details>()
const mode = ref<Profile['performance']>('standard')
const quality = ref(75)
const pending = ref<number[]>()
const file = ref<HTMLInputElement>()
const saving = ref(false)
const failure = ref('')
const bytes = computed(() => pending.value ?? data.value?.current)
const summary = computed(() => bytes.value && validEdid(bytes.value) ? edidSummary(bytes.value) : null)
const changed = computed(() => data.value && (mode.value !== data.value.profile.performance ||
  quality.value !== data.value.profile.quality || pending.value !== undefined))
const endpoint = '/video/device-settings'
watch(device, async (selected, _, onCleanup) => {
  data.value = undefined
  failure.value = ''
  pending.value = undefined
  if (!selected) return
  let expired = false
  onCleanup(() => { expired = true })
  try {
    const result = await request<Details>(endpoint + '?device=' + encodeURIComponent(selected.path), {}, { toastOnError: false })
    if (expired) return
    data.value = result
    mode.value = result.profile.performance
    quality.value = result.profile.quality
  } catch (err) {
    if (!expired) failure.value = String(err)
  }
})
async function loadFile() {
  const item = file.value?.files?.[0]
  if (!item || !file.value) return
  file.value.value = ''
  const selected = device.value
  try {
    const buffer = item.size === 256 ? Array.from(new Uint8Array(await item.arrayBuffer())) : []
    if (!validEdid(buffer)) throw new Error()
    if (selected === device.value) pending.value = buffer
  } catch { toast.error(t('captureCard.invalid')) }
}
function download() {
  if (!data.value?.current) return
  const a = document.createElement('a')
  a.href = URL.createObjectURL(new Blob([new Uint8Array(data.value.current)]))
  a.download = 'display-edid.bin'
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 1000)
}
async function save() {
  if (!device.value || !data.value || saving.value) return
  saving.value = true
  try {
    const profile = { performance: mode.value, quality: quality.value,
      edid: pending.value ?? null }
    await request(endpoint, { method: 'PUT', body: JSON.stringify({
      device: device.value.path, key: data.value.key, profile,
    }) })
    toast.success(t('captureCard.saved'))
    device.value = null
  } catch { /* Request layer displays the error. */ }
  finally { saving.value = false }
}
</script>

<template>
  <Dialog :open="!!device" @update:open="v => { if (!v && !saving) device = null }">
    <DialogContent class="max-h-[90dvh] overflow-y-auto sm:max-w-[490px]" :show-close-button="!saving">
      <DialogHeader>
        <DialogTitle>{{ t('captureCard.title') }}</DialogTitle>
        <DialogDescription class="break-all">{{ data?.model ?? device?.tuning_model }}<template v-if="data"> · USB {{ data.usb_version }}.0</template> · {{ device?.name }} ({{ device?.path }})</DialogDescription>
      </DialogHeader>
      <p class="inline-flex w-fit items-center gap-1.5 rounded-md bg-warning/10 px-2 py-1 text-xs text-warning" role="note">
        <AlertTriangle class="size-3.5 shrink-0" />{{ t('captureCard.warning') }}
      </p>
      <p v-if="failure" role="alert" class="text-sm text-destructive">{{ failure }}</p>
      <Loader2 v-else-if="!data" class="mx-auto my-8 size-5 animate-spin" />
      <template v-else>
        <fieldset class="space-y-3" :disabled="saving">
          <legend class="mb-2 flex items-center gap-2 text-sm font-medium"><Gauge class="size-4" />{{ t('captureCard.boost') }}</legend>
          <div class="grid grid-cols-3 gap-1 rounded-lg bg-muted p-1">
            <button v-for="m in modes" :key="m" type="button" :aria-pressed="mode === m"
              class="rounded-md py-2 text-sm text-muted-foreground aria-pressed:bg-background aria-pressed:font-medium aria-pressed:text-foreground aria-pressed:shadow-sm"
              @click="mode = m">{{ t('captureCard.' + m) }}</button>
          </div>
          <template v-if="data.model === 'MS2109'">
            <div class="flex justify-between text-sm">
              <label for="card-quality">{{ t('captureCard.quality') }}</label>
              <span class="text-xs text-muted-foreground">{{ t('captureCard.factory') }} 75</span>
            </div>
            <div class="flex items-center gap-3">
              <input id="card-quality" v-model.number="quality" type="range" min="35" max="85" step="5" class="min-w-0 flex-1 accent-primary" />
              <output class="w-8 text-right text-sm tabular-nums">{{ quality }}</output>
            </div>
            <p class="text-xs text-muted-foreground">{{ t('captureCard.scope') }}</p>
          </template>
          <p v-else class="text-xs text-muted-foreground">{{ t(data.usb_version === 3 ? 'captureCard.usb3' : 'captureCard.usb2') }}</p>
          <p v-if="data.error" class="text-xs text-destructive" role="alert">{{ data.error }}</p>
          <p v-else-if="mode !== data.profile.performance || quality !== data.profile.quality" class="text-xs text-muted-foreground">{{ t('targets.unsaved') }}</p>
          <p v-else class="text-xs text-muted-foreground">{{ t(data.applied ? 'captureCard.applied' : data.running ? 'captureCard.pending' : 'captureCard.idle') }}</p>
        </fieldset>
        <fieldset v-if="data.current" :disabled="saving" class="space-y-3">
          <legend class="mb-2 text-sm font-medium">{{ t('captureCard.edid') }}</legend>
          <div class="flex items-center gap-3 rounded-lg border p-3">
            <Monitor class="size-6 text-muted-foreground" />
            <div class="min-w-0 flex-1">
              <p class="truncate text-sm font-medium">{{ summary?.name ?? t('captureCard.invalid') }}</p>
              <p class="text-xs text-muted-foreground">{{ summary?.timing }}</p>
            </div>
            <span class="text-xs text-muted-foreground">{{ t(pending === undefined ? 'captureCard.current' : 'captureCard.preview') }}</span>
          </div>
          <div class="grid grid-cols-2 gap-1.5">
            <Button type="button" size="sm" variant="outline" @click="download"><Download />{{ t('captureCard.download') }}</Button>
            <Button type="button" size="sm" variant="outline" @click="file?.click()"><Upload />{{ t('captureCard.import') }}</Button>
            <input ref="file" type="file" hidden accept=".bin,.edid" @change="loadFile" />
          </div>
          <p class="text-xs text-muted-foreground">{{ t('captureCard.ram') }}</p>
        </fieldset>
        <DialogFooter>
          <Button variant="outline" :disabled="saving" @click="device = null">{{ t('common.cancel') }}</Button>
          <Button :disabled="!changed || saving" @click="save"><Loader2 v-if="saving" class="animate-spin" />{{ t('common.apply') }}</Button>
        </DialogFooter>
      </template>
    </DialogContent>
  </Dialog>
</template>
