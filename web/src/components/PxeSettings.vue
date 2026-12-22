<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ChevronRight, Play, RefreshCw, Save, Square, Upload } from 'lucide-vue-next'
import { msdApi } from '@/api'
import { pluginsApi, type ConfigValue, type Plugin } from '@/api/plugins'
import { usePluginStore } from '@/stores/plugins'
import { pluginText } from '@/lib/pluginNavigation'
import { Button } from '@/components/ui/button'
import { CardContent, CardHeader } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import SettingsHelp from '@/components/SettingsHelp.vue'
import { Switch } from '@/components/ui/switch'
import CardTitle from '@/components/SettingsCardTitle.vue'

interface ImageRow {
  id: string
  name: string
  kind?: 'ubuntu' | 'debian' | 'rescue' | 'windows' | 'winpe'
  title?: string
  download?: number
  reason?: string
  published: boolean
}
interface PxeStatus {
  serving?: boolean
  smb?: boolean
  smb_bytes?: number
  url?: string
  problem?: string
  interfaces?: { id: string; name: string; ip: string; mask: string }[]
  library?: { id: string; path: string }
  images?: ImageRow[]
  truncated?: boolean
}

const props = defineProps<{ plugin: Plugin }>()
const { t, locale } = useI18n()
const store = usePluginStore()
const status = computed(() => props.plugin.runtime.fields as PxeStatus)
const starting = ref(false)
const ready = computed(() => props.plugin.runtime.phase === 'running')
const busy = ref(false)
const progress = ref<number>()
const upload = ref<HTMLInputElement>()
const form = ref<HTMLFormElement>()
const formId = useId()
const advanced = ref(false)
const draft = ref<Record<string, ConfigValue>>({})
const message = ref('')
const active = computed(() => starting.value || !!status.value.serving)
const locked = computed(() => busy.value || active.value)
const images = computed(() => status.value.images ?? [])
const compatible = computed(() => images.value.filter(i => i.title).map(i => i.id))
const selected = computed(() => Array.isArray(draft.value.selected) ? draft.value.selected : [])
const checked = computed(() => selected.value.filter(id => compatible.value.includes(id)))
const interfaces = computed(() => status.value.interfaces?.map(nic => nic.id) ?? [])
const windowsSelected = computed(() => images.value.some(i =>
  i.kind === 'windows' && checked.value.includes(i.id),
))
const confirmed = computed(() => !!status.value.library && draft.value.library === status.value.library.id)
const fields = computed(() => props.plugin.manifest.config_schema.filter(field =>
  !['selected', 'library', 'publish'].includes(field.key) && (!field.when || draft.value[field.when.key] === field.when.equals),
))
const advancedKeys = ['port', 'efi']
const groups = computed(() => ({
  basic: fields.value.filter(field => !advancedKeys.includes(field.key)),
  advanced: fields.value.filter(field => advancedKeys.includes(field.key)),
}))
const dirty = computed(() => JSON.stringify(draft.value) !== JSON.stringify(props.plugin.config))
const state = computed(() => !ready.value ? t('plugins.' + props.plugin.runtime.phase)
  : active.value ? t(status.value.url ? 'pxe.serving' : 'pxe.starting') : t('pxe.idle'))

watch(() => JSON.stringify(props.plugin.config), () => {
  draft.value = { ...props.plugin.config }
  // Older plugin packages still accept an automatic publishing mode.
  if ('publish' in draft.value) draft.value.publish = 'selected'
}, { immediate: true })

watch([interfaces, () => draft.value.interface, active], ([ids, current, serving]) => {
  if (!serving && ids[0] && !ids.includes(String(current))) updateChoice('interface', ids[0])
}, { immediate: true })

watch(() => props.plugin.runtime, () => {
  if (status.value.serving || status.value.problem || !ready.value) starting.value = false
})

// Keep the raw diagnostic available for unexpected filesystem and parser errors.
function diagnostic(raw?: string) {
  if (!raw) return ''
  if (raw.startsWith('Unsupported ISO.')) return t('pxe.unsupported')
  if (raw.startsWith('Debian netinst')) return t('pxe.netinst')
  if (raw.startsWith('Windows / WinPE')) return t('pxe.oldPlugin')
  if (/^(Invalid (boot\.wim|WIM)|Missing bootable WIM)/.test(raw)) return t('pxe.badWim')
  if (/^(Invalid|Multiple|Mismatched) Windows installation/.test(raw)) return t('pxe.badSource')
  if (raw.startsWith('DVD installation')) return t('pxe.dvd')
  if (raw.startsWith('Only Ubuntu Server')) return t('pxe.ubuntuVersion')
  if (raw.startsWith('Expected ') && /amd64|x86[_-]64/.test(raw)) return t('pxe.arch')
  if (raw.startsWith('Missing ')) return t('pxe.missing', { file: raw.slice(8) })
  if (raw.startsWith('MSD scan failed: ')) {
    return t(status.value.library ? 'pxe.scanRecovered' : 'pxe.scanFailed', { reason: raw.slice(17) })
  }
  if (raw.startsWith('MSD library changed')) return t('pxe.newLibrary')
  if (raw.startsWith('Interface or IP address removed')) return t('pxe.lostInterface')
  if (/^(Invalid DHCP pool|Check DHCP pool)/.test(raw)) return t('pxe.invalidPool')
  const port = raw.match(/^Cannot bind ((?:TCP|UDP) port \d+) on ([^ ]+)/)
  if (port?.[1] === 'TCP port 445') return t('pxe.smbBusy', { nic: port[2] })
  if (port) return t('pxe.busyPort', { port: port[1], nic: port[2] })
  return raw
}

async function run(operation: () => Promise<void>) {
  busy.value = true
  message.value = ''
  try {
    await operation()
    await store.refresh()
  } catch (error) {
    message.value = error instanceof Error ? error.message : String(error)
  } finally {
    busy.value = false
  }
}

function enable(enabled: boolean) {
  return run(async () => {
    if (enabled) await msdApi.listImages()
    store.upsert(await pluginsApi.configure('pxe', { enabled }))
  })
}

function setAutostart(autostart: boolean) {
  return run(async () => {
    store.upsert(await pluginsApi.configure('pxe', { autostart }))
  })
}

function toggle(id: string) {
  draft.value.selected = selected.value.includes(id)
    ? selected.value.filter(v => v !== id) : [...selected.value, id]
}

function updateChoice(key: string, value: string) {
  draft.value[key] = value
  if (key === 'interface' && value.endsWith('/24') && !draft.value.pool_start && !draft.value.pool_end) {
    const network = value.split(' ')[1]?.split('.').slice(0, 3).join('.')
    draft.value.pool_start = network + '.100'
    draft.value.pool_end = network + '.150'
  }
}

async function save(start: boolean) {
  if (locked.value || !interfaces.value.length || !form.value || !status.value.library) return
  if (!advanced.value && form.value.querySelector('[hidden] input:invalid')) {
    advanced.value = true
    await nextTick()
  }
  if (!form.value.reportValidity()) return
  const cfg = { ...draft.value, library: status.value.library.id,
    selected: checked.value }
  if (!confirmed.value && props.plugin.config.library &&
    !window.confirm(t('pxe.libraryChanged', { path: status.value.library.path }))) return
  if (start) {
    const server = draft.value.mode === 'server' ? t('pxe.confirmServer', {
      start: draft.value.pool_start, end: draft.value.pool_end,
    }) : ''
    if (!window.confirm([t('pxe.confirmStart', { net: draft.value.interface }), server,
      windowsSelected.value ? t('pxe.smbNotice') : ''].filter(Boolean).join('\n\n'))) return
  }
  return run(async () => {
    if (JSON.stringify(cfg) !== JSON.stringify(props.plugin.config)) {
      store.upsert(await pluginsApi.configure('pxe', { config: cfg }))
    }
    if (!start) return
    // Configuration changes restart the adapter. Only start the exact settings
    // that the operator confirmed, even if another browser edits them.
    for (let i = 0; i < 30; i++) {
      const current = (await pluginsApi.list()).find(p => p.manifest.id === 'pxe')
      if (!current?.enabled || JSON.stringify(current.config) !== JSON.stringify(cfg)) break
      const runtime = current.runtime.fields as PxeStatus
      if (current.runtime.phase === 'running' && runtime.library?.id === cfg.library) {
        await pluginsApi.action('pxe', 'start_serving')
        starting.value = true
        return
      }
      await new Promise(resolve => setTimeout(resolve, 400))
    }
    message.value = t('pxe.retry')
  })
}

function stop() {
  if (window.confirm(t('pxe.confirmStop'))) {
    void run(async () => {
      await pluginsApi.action('pxe', 'stop_serving')
      starting.value = false
    })
  }
}

async function uploadImage() {
  const file = upload.value?.files?.[0]
  if (!file || !upload.value) return
  upload.value.value = ''
  message.value = ''
  if (!/\.iso$/i.test(file.name)) {
    message.value = t('pxe.isoOnly')
    return
  }
  progress.value = 0
  try {
    await msdApi.uploadImage(file, n => { progress.value = Math.round(n) })
    await pluginsApi.action('pxe', 'rescan')
  } catch (error) {
    message.value = error instanceof Error ? error.message : String(error)
  } finally {
    progress.value = undefined
  }
}
</script>

<template>
  <!-- Keep service controls below the sticky mobile section toolbar. -->
  <CardHeader class="settings-card-heading max-sm:top-[calc(3rem+1px)]! sm:max-md:top-[calc(3.75rem+1px)]!">
    <div class="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
      <CardTitle :help="pluginText(plugin.manifest.description, locale)">{{ t('pxe.service') }}</CardTitle>
      <p class="text-xs text-muted-foreground" role="status">
        <span class="mr-1 inline-block size-2 rounded-full" :class="status.url ? 'bg-emerald-500' : 'bg-muted-foreground/60'" />
        {{ state }} {{ status.url }}
      </p>
    </div>
    <div class="settings-card-actions flex flex-wrap items-center gap-2">
      <Button v-if="!plugin.enabled" size="sm" :disabled="busy" @click="enable(true)">
        <Play />{{ t('pxe.enable') }}
      </Button>
      <Button v-else-if="active" size="sm" variant="outline" :disabled="busy" @click="stop"><Square />{{ t('pxe.stop') }}</Button>
      <template v-else-if="ready">
        <Button size="sm" variant="outline" :disabled="busy || !dirty || !interfaces.length || !status.library" @click="save(false)"><Save />{{ t('common.save') }}</Button>
        <Button size="sm" :disabled="busy || !interfaces.length || !status.library" @click="save(true)"><Play />{{ t('pxe.start') }}</Button>
      </template>
    </div>
  </CardHeader>
  <CardContent class="min-w-0 space-y-4 text-sm">
    <p v-if="message || plugin.runtime.error || status.problem" role="alert" class="break-words text-destructive">
      {{ message || plugin.runtime.error || diagnostic(status.problem) }}
    </p>
    <p v-if="!ready" class="text-muted-foreground">{{ t('pxe.intro') }}</p>
    <template v-else>
      <form ref="form" @submit.prevent="save(false)">
        <template v-for="(group, section) in groups" :key="section">
          <button v-if="section === 'advanced'" type="button" class="mt-3 flex items-center gap-1 text-muted-foreground hover:text-foreground"
            :aria-expanded="advanced" :aria-controls="formId" @click="advanced = !advanced">
            <ChevronRight class="size-4 transition-transform" :class="{ 'rotate-90': advanced }" />
            {{ t('pxe.advanced') }}
          </button>
          <fieldset :hidden="section === 'advanced' && !advanced" :id="section === 'advanced' ? formId : undefined"
            :disabled="locked" class="grid min-w-0 gap-3 sm:grid-cols-2 sm:gap-x-5" :class="{ 'mt-3': section === 'advanced' }">
            <div v-for="field in group" :key="field.key" class="grid min-w-0 content-start gap-1.5">
              <div class="flex min-h-6 items-center gap-1">
                <label class="font-medium" :for="`${formId}-${field.key}`">{{ pluginText(field.label, locale) }}</label>
                <SettingsHelp v-if="field.key === 'mode'" :content="t(draft.mode === 'server' ? 'pxe.offline' : 'pxe.proxy')" />
              </div>
              <Select v-if="field.kind === 'select' || field.key === 'interface'"
                :disabled="locked || (field.key === 'interface' && !interfaces.length)"
                :model-value="field.key === 'interface' && !interfaces.length ? '' : String(draft[field.key])"
                @update:model-value="value => typeof value === 'string' && updateChoice(field.key, value)">
                <SelectTrigger :id="`${formId}-${field.key}`" class="w-full min-w-0">
                  <SelectValue :placeholder="t('pxe.noInterface')" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem v-for="choice in field.key === 'interface' ? interfaces : field.choices" :key="choice" :value="choice">
                    {{ pluginText(field.choice_labels?.[choice], locale) || choice }}
                  </SelectItem>
                </SelectContent>
              </Select>
              <Input v-else :id="`${formId}-${field.key}`" :model-value="String(draft[field.key])"
                :type="field.kind === 'integer' ? 'number' : 'text'" :min="field.min ?? undefined" :max="field.max ?? undefined"
                :required="!['gateway', 'dns'].includes(field.key)"
                @update:model-value="draft[field.key] = field.kind === 'integer' ? Number($event) : String($event).trim()" />
            </div>
          </fieldset>
        </template>
      </form>
      <div class="flex flex-wrap items-center justify-between gap-2 border-t pt-4">
        <div class="flex items-center gap-1">
          <h3 class="font-semibold">{{ t('pxe.images') }}</h3>
          <span class="ml-1 text-xs tabular-nums text-muted-foreground">{{ checked.length }} / {{ compatible.length }}</span>
          <SettingsHelp :content="[status.library?.path, t('pxe.safety')].filter(Boolean).join(' · ')" />
        </div>
        <div class="flex flex-wrap gap-2">
          <input ref="upload" class="hidden" type="file" accept=".iso" @change="uploadImage" />
          <Button size="sm" variant="outline" :disabled="busy || progress !== undefined" @click="upload?.click()">
            <Upload />{{ progress === undefined ? t('pxe.upload') : progress + '%' }}
          </Button>
          <Button size="sm" variant="outline" :disabled="busy" @click="run(async () => { await pluginsApi.action('pxe', 'rescan') })">
            <RefreshCw />{{ t('pxe.rescan') }}
          </Button>
        </div>
      </div>
      <p v-if="status.truncated" class="text-destructive">{{ t('pxe.truncated') }}</p>
      <p v-if="!images.length" class="text-muted-foreground">{{ t('pxe.empty') }}</p>
      <template v-else>
        <div class="overflow-hidden rounded-lg border">
          <label v-if="compatible.length > 1" class="flex items-center gap-3 bg-muted/50 px-3 py-2 text-xs text-muted-foreground">
            <input type="checkbox" class="size-4 accent-primary" :disabled="locked"
              :checked="checked.length === compatible.length"
              :indeterminate="checked.length > 0 && checked.length < compatible.length"
              @change="draft.selected = ($event.target as HTMLInputElement).checked ? compatible : []" />
            {{ t('pxe.selectAll') }}
          </label>
          <ul class="divide-y">
            <li v-for="image in images" :key="image.id" class="flex items-center gap-2 px-3 py-2.5"
              :class="{ 'hover:bg-muted/30': !locked && image.title }">
              <label class="flex min-w-0 flex-1 items-center gap-3" :class="{ 'cursor-pointer': !locked && image.title }">
                <input type="checkbox" class="size-4 shrink-0 accent-primary" :disabled="locked || !image.title"
                  :checked="checked.includes(image.id)" @change="toggle(image.id)" />
                <span class="min-w-0">
                  <span class="block break-all font-medium">{{ image.name }}</span>
                  <span class="block break-words text-xs text-muted-foreground" :title="image.reason">
                    {{ image.title ? image.title + ' · ' + image.id.slice(0, 6) : diagnostic(image.reason) }}
                    <template v-if="image.download"> · {{ t(image.kind === 'windows' ? 'pxe.bootDownload' : 'pxe.download', { size: (image.download / 2 ** 30).toFixed(2) }) }}</template>
                  </span>
                </span>
              </label>
              <SettingsHelp v-if="image.kind === 'windows' || image.kind === 'winpe' || image.kind === 'rescue'"
                :content="t(image.kind === 'rescue' ? 'pxe.rescueMemory' : 'pxe.' + image.kind)" />
              <span v-if="status.url && image.published && (image.kind !== 'windows' || status.smb)"
                class="shrink-0 text-xs text-emerald-600 dark:text-emerald-400">{{ t('pxe.published') }}</span>
            </li>
          </ul>
        </div>
      </template>
      <p v-if="status.smb" class="text-xs text-muted-foreground">
        {{ t('pxe.smbActive') }}
        <span v-if="status.smb_bytes">{{ t('pxe.smbRead', { size: (status.smb_bytes / 2 ** 20).toFixed(1) }) }}</span>
      </p>
      <p v-if="checked.length < selected.length && status.library" class="font-medium">{{ t('pxe.replaced') }}</p>
    </template>
    <div v-if="plugin.enabled" class="flex flex-wrap items-center justify-between gap-2 border-t pt-3">
      <label class="flex items-center gap-2 text-xs text-muted-foreground">
        <Switch :model-value="plugin.autostart" :disabled="busy" @update:model-value="setAutostart" />
        {{ t('pxe.autostart') }}
      </label>
      <Button v-if="!active" size="sm" variant="ghost" :disabled="busy" @click="enable(false)">{{ t('pxe.disable') }}</Button>
    </div>
  </CardContent>
</template>
