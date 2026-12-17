<script lang="ts">
import { ref } from 'vue'

// A popover can unmount while its request is still in flight.
const wolSending = ref(false)
const wolMutationPending = ref(false)
const historyRevision = ref(0)
</script>

<script setup lang="ts">
import { computed, watch, nextTick, useId, onMounted, onUnmounted } from 'vue'
import { useI18n } from 'vue-i18n'
import { Button } from '@/components/ui/button'
import { Separator } from '@/components/ui/separator'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Power, RotateCcw, CircleDot, Wifi, Send, HardDrive, Pencil, Plus } from 'lucide-vue-next'
import { atxApi } from '@/api'
import { atxConfigApi, type WolDeviceEntry, type WolHistoryEntry } from '@/api/config'
import { ApiError } from '@/api/request'
import { toast } from 'vue-sonner'

type AtxAction = 'short' | 'long' | 'reset'

const minActionFeedbackMs = 800
const actionDurations: Record<AtxAction, number> = {
  short: 500,
  long: 5000,
  reset: 500,
}

const emit = defineEmits<{
  (e: 'close'): void
  (e: 'powerShort'): void
  (e: 'powerLong'): void
  (e: 'reset'): void
}>()

const props = withDefaults(defineProps<{
  /** Whether a hardware ATX controller is configured and available. */
  atxEnabled?: boolean
}>(), {
  atxEnabled: false,
})

const { t } = useI18n()

const activeTab = ref(props.atxEnabled ? 'atx' : 'wol')
const showAtxControls = computed(() => props.atxEnabled)
const tabTriggerClass = 'h-8 rounded-md border-0 bg-transparent text-center text-xs text-muted-foreground shadow-none hover:text-foreground data-[state=active]:border-0 data-[state=active]:bg-background data-[state=active]:text-foreground data-[state=active]:shadow-sm'

const powerState = ref<'on' | 'off' | 'unknown'>('unknown')
const hddState = ref<'active' | 'inactive' | 'unknown'>('unknown')
let powerStateTimer: number | null = null
let actionTimer: number | null = null

const wolMacAddress = ref('')
const wolHistory = ref<WolHistoryEntry[]>([])
const wolDevices = ref<WolDeviceEntry[]>([])
const wolLoadingHistory = ref(false)
const wolLoadingDevices = ref(false)
const wolHistoryError = ref(false)
const wolDevicesError = ref<'unsupported' | 'failed' | null>(null)
const editor = ref<{ mac: string; exists: boolean } | null>(null)
const aliasDraft = ref('')
const aliasError = ref('')
const confirmRemoval = ref(false)
const macId = useId()
const aliasId = useId()
const editorForm = ref<HTMLFormElement | null>(null)
let editorTrigger: HTMLElement | null = null
let historyRequest = 0
let devicesRequest = 0
let disposed = false
const activeAction = ref<AtxAction | null>(null)

const actionBusy = computed(() => activeAction.value !== null)

const powerStateIconColor = computed(() => {
  switch (powerState.value) {
    case 'on': return 'text-success'
    case 'off': return 'text-muted-foreground'
    default: return 'text-warning'
  }
})

const powerStateTextColor = computed(() => {
  switch (powerState.value) {
    case 'on': return 'text-success'
    default: return ''
  }
})

const powerStateText = computed(() => {
  switch (powerState.value) {
    case 'on': return t('atx.stateOn')
    case 'off': return t('atx.stateOff')
    default: return t('atx.stateUnknown')
  }
})

const hddStateIconColor = computed(() => {
  switch (hddState.value) {
    case 'active': return 'text-success'
    case 'inactive': return 'text-muted-foreground'
    default: return 'text-warning'
  }
})

const hddStateTextColor = computed(() => {
  switch (hddState.value) {
    case 'active': return 'text-success'
    default: return ''
  }
})

const hddStateText = computed(() => {
  switch (hddState.value) {
    case 'active': return t('atx.hddActive')
    case 'inactive': return t('atx.hddInactive')
    default: return t('atx.stateUnknown')
  }
})

function handleAction(action: AtxAction) {
  if (actionBusy.value) return

  console.log('[AtxPopover] Running action:', action)
  activeAction.value = action

  if (action === 'short') emit('powerShort')
  else if (action === 'long') emit('powerLong')
  else emit('reset')

  if (actionTimer !== null) {
    window.clearTimeout(actionTimer)
  }
  actionTimer = window.setTimeout(() => {
    activeAction.value = null
    actionTimer = null
    refreshPowerState().catch(() => {})
  }, Math.max(actionDurations[action], minActionFeedbackMs))
}

function normalizeMac(input: string) {
  const mac = input.trim()
  if (/^(?:[0-9a-f]{2}[:-]){5}[0-9a-f]{2}$/i.test(mac)) {
    return mac.toUpperCase().replace(/-/g, ':')
  }
  if (/^[0-9a-f]{12}$/i.test(mac)) {
    return mac.toUpperCase().match(/.{2}/g)?.join(':') ?? null
  }
  return null
}

const normalizedMac = computed(() => normalizeMac(wolMacAddress.value))
const savedMacs = computed(() => new Map(wolDevices.value.map(device => [device.mac_address, device])))
const selectedDevice = computed(() => savedMacs.value.get(normalizedMac.value ?? ''))
const recentDevices = computed(() => wolHistory.value.filter(row => !savedMacs.value.has(row.mac_address)).slice(0, 5))
const canEditDevices = computed(() => wolDevicesError.value !== 'unsupported' && !wolMutationPending.value)

async function sendWol(event: KeyboardEvent | MouseEvent) {
  if (event instanceof KeyboardEvent) {
    if (event.repeat || event.isComposing) return
    event.preventDefault()
  }
  const mac = normalizedMac.value
  if (!mac || wolSending.value) return

  wolSending.value = true
  try {
    await atxConfigApi.sendWol(mac)
    toast.success(t('atx.wolSent'))
    historyRevision.value++
  } catch {
    toast.error(t('atx.wolFailed'))
  } finally {
    wolSending.value = false
  }
}

async function loadWolHistory() {
  const request = ++historyRequest
  wolLoadingHistory.value = true
  wolHistoryError.value = false
  try {
    const response = await atxConfigApi.getWolHistory(50)
    if (request === historyRequest) wolHistory.value = response.history
  } catch {
    if (request === historyRequest) wolHistoryError.value = true
  } finally {
    if (request === historyRequest) wolLoadingHistory.value = false
  }
}

async function loadWolDevices() {
  if (wolMutationPending.value) return
  const request = ++devicesRequest
  wolLoadingDevices.value = true
  wolDevicesError.value = null
  try {
    const response = await atxConfigApi.getWolDevices()
    if (request === devicesRequest) wolDevices.value = response.devices
  } catch (error) {
    if (request === devicesRequest) {
      wolDevicesError.value = error instanceof ApiError && error.status === 404 ? 'unsupported' : 'failed'
    }
  } finally {
    if (request === devicesRequest) wolLoadingDevices.value = false
  }
}

async function editAlias(mac: string, event: MouseEvent) {
  if (!canEditDevices.value) return
  const device = savedMacs.value.get(mac)
  editor.value = { mac, exists: !!device }
  editorTrigger = event.currentTarget as HTMLElement
  aliasDraft.value = device?.alias ?? ''
  aliasError.value = ''
  confirmRemoval.value = false
  await nextTick()
  editorForm.value?.querySelector('input')?.focus()
}

async function closeEditor() {
  const trigger = editorTrigger
  editor.value = null
  editorTrigger = null
  confirmRemoval.value = false
  await nextTick()
  if (trigger?.isConnected && !trigger.matches(':disabled')) trigger.focus()
  else document.getElementById(macId)?.focus()
}

function cancelEditor() {
  if (!wolMutationPending.value) void closeEditor()
}

function handleWolEscape(event: KeyboardEvent) {
  if (!editor.value) return
  event.preventDefault()
  event.stopPropagation()
  cancelEditor()
}

async function askToRemoveAlias() {
  confirmRemoval.value = true
  aliasError.value = ''
  await nextTick()
  editorForm.value?.querySelector<HTMLButtonElement>('button[type="submit"]')?.focus()
}

async function changeAlias(remove: boolean) {
  const target = editor.value
  if (!target || wolMutationPending.value) return
  const alias = aliasDraft.value.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '')
  if (!remove && (!alias || Array.from(alias).length > 64 || /\p{Cc}/u.test(aliasDraft.value))) {
    aliasError.value = 'atx.aliasInvalid'
    return
  }

  wolMutationPending.value = true
  aliasError.value = ''
  // A read started before this write must never replace the result.
  devicesRequest++
  wolLoadingDevices.value = false
  try {
    if (remove) {
      await atxConfigApi.removeWolDevice(target.mac)
      if (disposed) return
      wolDevices.value = wolDevices.value.filter(device => device.mac_address !== target.mac)
    } else {
      const device = await atxConfigApi.saveWolDevice(target.mac, alias)
      if (disposed) return
      const index = wolDevices.value.findIndex(row => row.mac_address === target.mac)
      if (index === -1) wolDevices.value.push(device)
      else wolDevices.value[index] = device
    }
    toast.success(t(remove ? 'atx.aliasRemoved' : 'atx.aliasSaved'))
    void closeEditor()
  } catch (error) {
    if (!disposed) {
      if (error instanceof ApiError && error.status === 404 && !remove) {
        wolDevicesError.value = 'unsupported'
        aliasError.value = 'atx.devicesUnsupported'
      } else if (error instanceof ApiError && error.status === 409 && !remove) {
        aliasError.value = 'atx.devicesFull'
      } else {
        aliasError.value = remove ? 'atx.aliasRemoveFailed' : 'atx.aliasSaveFailed'
      }
    }
  } finally {
    wolMutationPending.value = false
  }
}

async function refreshPowerState() {
  try {
    const state = await atxApi.status()
    powerState.value = state.power_status
    hddState.value = state.hdd_status
  } catch {
    powerState.value = 'unknown'
    hddState.value = 'unknown'
  }
}

onMounted(() => {
  refreshPowerState().catch(() => {})
  powerStateTimer = window.setInterval(() => {
    refreshPowerState().catch(() => {})
  }, 3000)
})

onUnmounted(() => {
  disposed = true
  historyRequest++
  devicesRequest++
  if (powerStateTimer !== null) {
    window.clearInterval(powerStateTimer)
    powerStateTimer = null
  }
  if (actionTimer !== null) {
    window.clearTimeout(actionTimer)
    actionTimer = null
  }
})

watch(
  () => activeTab.value,
  (tab) => {
    if (tab === 'wol') {
      void loadWolHistory()
      void loadWolDevices()
    }
  },
  { immediate: true },
)

watch(historyRevision, () => {
  if (activeTab.value === 'wol') void loadWolHistory()
})

watch(wolMutationPending, (pending) => {
  if (!pending && activeTab.value === 'wol') void loadWolDevices()
})

watch(showAtxControls, (enabled) => {
  // A disabled ATX controller must never leave the hidden ATX tab selected.
  if (!enabled) activeTab.value = 'wol'
})
</script>

<template>
  <div class="p-2.5 space-y-2.5">
    <Tabs v-model="activeTab">
      <TabsList v-if="showAtxControls" class="grid h-auto w-full grid-cols-2 gap-1 rounded-md border border-border bg-muted p-0.5">
        <TabsTrigger
          value="atx"
          :class="tabTriggerClass"
        >
          <Power class="size-3 mr-1" />
          {{ t('atx.title') }}
        </TabsTrigger>
        <TabsTrigger
          value="wol"
          :class="tabTriggerClass"
        >
          <Wifi class="size-3 mr-1" />
          {{ t('atx.wol') }}
        </TabsTrigger>
      </TabsList>

      <!-- ATX Tab -->
      <TabsContent v-if="showAtxControls" value="atx" class="mt-2.5 space-y-2.5">
        <!-- Status -->
        <div class="grid grid-cols-2 gap-2">
          <div class="flex min-w-0 items-center gap-2 rounded-md border bg-muted/40 px-2 py-1.5">
            <Power :class="['size-4 shrink-0', powerStateIconColor]" />
            <div class="min-w-0">
              <p class="truncate text-[11px] leading-none text-muted-foreground">{{ t('atx.powerState') }}</p>
              <p :class="['mt-1 truncate text-xs font-medium leading-none', powerStateTextColor]">{{ powerStateText }}</p>
            </div>
          </div>
          <div class="flex min-w-0 items-center gap-2 rounded-md border bg-muted/40 px-2 py-1.5">
            <HardDrive :class="['size-4 shrink-0', hddStateIconColor]" />
            <div class="min-w-0">
              <p class="truncate text-[11px] leading-none text-muted-foreground">{{ t('atx.hddState') }}</p>
              <p :class="['mt-1 truncate text-xs font-medium leading-none', hddStateTextColor]">{{ hddStateText }}</p>
            </div>
          </div>
        </div>

        <Separator />

        <!-- Power Actions -->
        <div class="space-y-1">
          <Button
            variant="outline"
            size="sm"
            :disabled="actionBusy"
            :class="[
              'w-full justify-start gap-2 h-8 text-xs',
              activeAction === 'short' ? 'bg-muted text-muted-foreground' : '',
            ]"
            @click="handleAction('short')"
          >
            <Power class="size-3" />
            {{ t('atx.shortPress') }}
          </Button>

          <Button
            variant="outline"
            size="sm"
            :disabled="actionBusy"
            :class="[
              'h-8 w-full justify-start gap-2 text-xs text-warning hover:bg-warning/10 hover:text-warning',
              activeAction === 'long' ? 'bg-muted text-muted-foreground hover:text-muted-foreground hover:bg-muted dark:hover:bg-muted' : '',
            ]"
            @click="handleAction('long')"
          >
            <CircleDot class="size-3" />
            {{ t('atx.longPress') }}
          </Button>

          <Button
            variant="outline"
            size="sm"
            :disabled="actionBusy"
            :class="[
              'h-8 w-full justify-start gap-2 text-xs text-destructive hover:bg-destructive/10 hover:text-destructive',
              activeAction === 'reset' ? 'bg-muted text-muted-foreground hover:text-muted-foreground hover:bg-muted dark:hover:bg-muted' : '',
            ]"
            @click="handleAction('reset')"
          >
            <RotateCcw class="size-3" />
            {{ t('atx.reset') }}
          </Button>
        </div>
      </TabsContent>

      <!-- WOL Tab -->
      <TabsContent value="wol" class="mt-2.5 space-y-2.5" @keydown.esc="handleWolEscape">
        <div class="space-y-2">
          <Label :for="macId" class="text-xs">{{ t('atx.macAddress') }}</Label>
          <div class="flex gap-2">
            <Input
              :id="macId"
              v-model="wolMacAddress"
              placeholder="AA:BB:CC:DD:EE:FF"
              class="h-8 min-w-0 text-xs font-mono"
              @keydown.enter="sendWol"
            />
            <Button
              size="sm"
              class="h-8 px-3"
              :aria-label="t(wolSending ? 'atx.sendingWol' : 'atx.sendWol')"
              :title="t('atx.sendWol')"
              :aria-busy="wolSending"
              :disabled="!normalizedMac || wolSending"
              @click="sendWol"
            >
              <Send class="size-3.5" />
            </Button>
          </div>
          <p v-if="wolMacAddress && !normalizedMac" class="text-xs text-destructive">
            {{ t('atx.invalidMac') }}
          </p>
          <p v-if="selectedDevice" class="truncate text-xs text-muted-foreground" :title="selectedDevice.alias">
            {{ selectedDevice.alias }}
          </p>
          <Button
            v-if="wolDevicesError !== 'unsupported'"
            variant="outline"
            size="sm"
            class="h-8 text-xs"
            :disabled="!normalizedMac || !canEditDevices"
            @click="normalizedMac && editAlias(normalizedMac, $event)"
          >
            <Pencil v-if="selectedDevice" class="size-3.5" />
            <Plus v-else class="size-3.5" />
            {{ t(selectedDevice ? 'atx.editAlias' : 'atx.saveDevice') }}
          </Button>
        </div>

        <form
          v-if="editor"
          ref="editorForm"
          class="space-y-2 rounded-md border p-2"
          :aria-busy="wolMutationPending"
          @submit.prevent="changeAlias(confirmRemoval)"
        >
          <p class="font-mono text-xs">{{ editor.mac }}</p>
          <template v-if="confirmRemoval">
            <p class="text-xs">{{ t('atx.removeAliasConfirm') }}</p>
          </template>
          <template v-else>
            <Label :for="aliasId" class="text-xs">{{ t('atx.deviceAlias') }}</Label>
            <Input
              :id="aliasId"
              v-model="aliasDraft"
              class="h-8 text-xs"
              :disabled="wolMutationPending"
              :aria-invalid="aliasError === 'atx.aliasInvalid'"
              :aria-describedby="aliasError ? `${aliasId}-error` : undefined"
              @input="aliasError = ''"
            />
          </template>
          <p v-if="aliasError" :id="`${aliasId}-error`" role="alert" class="text-xs text-destructive">
            {{ t(aliasError) }}
          </p>
          <div class="flex flex-wrap gap-1">
            <Button type="submit" size="sm" class="h-8 text-xs" :variant="confirmRemoval ? 'destructive' : 'default'" :disabled="wolMutationPending">
              {{ t(wolMutationPending ? 'common.loading' : confirmRemoval ? 'atx.removeAlias' : 'common.save') }}
            </Button>
            <Button type="button" variant="ghost" size="sm" class="h-8 text-xs" :disabled="wolMutationPending" @click="cancelEditor">
              {{ t('common.cancel') }}
            </Button>
          </div>
          <Button
            v-if="editor.exists && !confirmRemoval"
            type="button"
            variant="ghost"
            size="sm"
            class="h-8 text-xs text-destructive"
            :disabled="wolMutationPending"
            @click="askToRemoveAlias"
          >
            {{ t('atx.removeAlias') }}
          </Button>
        </form>

        <div class="space-y-1">
          <Separator />
          <h3 class="text-xs font-medium">{{ t('atx.savedDevices') }}</h3>
          <p v-if="wolLoadingDevices" role="status" class="text-xs text-muted-foreground">{{ t('common.loading') }}</p>
          <p v-else-if="wolDevicesError === 'unsupported'" class="text-xs text-muted-foreground">
            {{ t('atx.devicesUnsupported') }}
          </p>
          <div v-else-if="wolDevicesError" class="flex items-center gap-2 text-xs text-destructive">
            <p role="alert">{{ t('atx.devicesLoadFailed') }}</p>
            <Button variant="outline" size="sm" class="h-7 text-xs" :disabled="wolMutationPending" @click="loadWolDevices">
              {{ t('common.retry') }}
            </Button>
          </div>
          <p v-else-if="!wolDevices.length" class="text-xs text-muted-foreground">{{ t('atx.noSavedDevices') }}</p>
          <ul v-if="wolDevices.length" class="max-h-40 space-y-1 overflow-y-auto">
            <li v-for="device in wolDevices" :key="device.mac_address" class="flex items-center gap-1">
              <Button
                variant="ghost"
                size="sm"
                class="h-auto min-w-0 flex-1 flex-col items-start gap-0 px-2 py-1 text-xs"
                :title="device.alias"
                @click="wolMacAddress = device.mac_address"
              >
                <span class="max-w-full truncate">{{ device.alias }}</span>
                <span class="font-mono text-muted-foreground">{{ device.mac_address }}</span>
              </Button>
              <Button
                variant="ghost"
                size="icon-sm"
                :aria-label="`${t('atx.editAlias')} (${device.mac_address})`"
                :title="t('atx.editAlias')"
                :disabled="!canEditDevices"
                @click="editAlias(device.mac_address, $event)"
              >
                <Pencil class="size-3.5" />
              </Button>
            </li>
          </ul>
        </div>

        <p v-if="wolLoadingHistory" role="status" class="text-xs text-muted-foreground">{{ t('common.loading') }}</p>
        <div v-else-if="wolHistoryError" class="flex items-center gap-2 text-xs text-destructive">
          <p role="alert">{{ t('atx.historyLoadFailed') }}</p>
          <Button variant="outline" size="sm" class="h-7 text-xs" @click="loadWolHistory">
            {{ t('common.retry') }}
          </Button>
        </div>
        <div v-if="recentDevices.length" class="space-y-1">
          <Separator />
          <h3 class="text-xs font-medium">{{ t('atx.recentMac') }}</h3>
          <ul class="space-y-1">
            <li v-for="device in recentDevices" :key="device.mac_address" class="flex items-center gap-1">
              <Button
                variant="ghost"
                size="sm"
                class="h-8 flex-1 justify-start px-2 font-mono text-xs"
                @click="wolMacAddress = device.mac_address"
              >
                {{ device.mac_address }}
              </Button>
              <Button
                v-if="wolDevicesError !== 'unsupported'"
                variant="ghost"
                size="icon-sm"
                :aria-label="`${t('atx.saveDevice')} (${device.mac_address})`"
                :title="t('atx.saveDevice')"
                :disabled="!canEditDevices"
                @click="editAlias(device.mac_address, $event)"
              >
                <Plus class="size-3.5" />
              </Button>
            </li>
          </ul>
        </div>
      </TabsContent>
    </Tabs>
  </div>
</template>
