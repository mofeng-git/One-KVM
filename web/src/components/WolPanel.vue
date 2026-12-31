<script setup lang="ts">
import { computed, nextTick, ref, useId } from 'vue'
import { useI18n } from 'vue-i18n'
import { Monitor, Pencil, Plus, Save, Send } from 'lucide-vue-next'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Separator } from '@/components/ui/separator'
import { ApiError } from '@/api/request'
import { normalizeMac, useWol } from '@/composables/useWol'

const { t } = useI18n()
const {
  named, recent, deviceState, historyState, targetState,
  canSend, canEdit, sending, saving, send, changeDevice,
  loadTargets, loadHistory, loadDevices,
} = useWol()

const wolMacAddress = ref('')
const normalizedMac = computed(() => normalizeMac(wolMacAddress.value))
const selectedDevice = computed(() => named.value.get(normalizedMac.value ?? ''))
const editLabel = computed(() => t(selectedDevice.value ? 'atx.editAlias' : 'atx.saveDevice'))
const editor = ref<{ mac: string; exists: boolean } | null>(null)
const aliasDraft = ref('')
const aliasError = ref('')
const confirmRemoval = ref(false)
const macId = useId()
const aliasId = useId()
const editorForm = ref<HTMLFormElement | null>(null)
let editorTrigger: HTMLElement | null = null

function sendOnEnter(event: KeyboardEvent) {
  if (event.repeat || event.isComposing) return
  event.preventDefault()
  void send(normalizedMac.value)
}

async function editAlias(mac: string, event: MouseEvent) {
  if (!canEdit.value) return
  const device = named.value.get(mac)
  editor.value = { mac, exists: !!device }
  editorTrigger = event.currentTarget as HTMLElement
  aliasDraft.value = device?.savedAlias ?? device?.alias ?? ''
  aliasError.value = ''
  if (device?.savedAlias) return askToRemoveAlias()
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
  if (!saving.value) void closeEditor()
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
  if (!target || !canEdit.value) return
  const alias = aliasDraft.value.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '')
  if (!remove && (!alias || Array.from(alias).length > 64 || /\p{Cc}/u.test(aliasDraft.value))) {
    aliasError.value = 'atx.aliasInvalid'
    return
  }

  aliasError.value = ''
  try {
    if (await changeDevice(target.mac, remove ? null : alias)) await closeEditor()
  } catch (error) {
    if (error instanceof ApiError && error.status === 409 && !remove) {
      aliasError.value = 'atx.devicesFull'
    } else {
      aliasError.value = remove ? 'atx.aliasRemoveFailed' : 'atx.aliasSaveFailed'
    }
  }
}
</script>

<template>
  <div class="space-y-2.5" @keydown.esc="handleWolEscape">
    <div class="space-y-2">
      <Label :for="macId" class="text-xs">{{ t('atx.macAddress') }}</Label>
      <div class="flex items-center gap-1.5">
        <Input
          :id="macId"
          v-model="wolMacAddress"
          placeholder="AA:BB:CC:DD:EE:FF"
          size="sm"
          class="min-w-0 flex-1 px-2 font-mono text-xs md:text-xs"
          @keydown.enter="sendOnEnter"
        />
        <Button
          v-if="deviceState !== 'unsupported' && !selectedDevice?.targetId"
          type="button"
          variant="outline"
          size="icon-sm"
          :aria-label="editLabel"
          :title="editLabel"
          :disabled="!normalizedMac || !canEdit"
          @click="normalizedMac && editAlias(normalizedMac, $event)"
        >
          <Pencil v-if="selectedDevice" class="size-3.5" />
          <Save v-else class="size-3.5" />
        </Button>
        <Button
          type="button"
          size="icon-sm"
          :aria-label="t(sending ? 'atx.sendingWol' : 'atx.sendWol')"
          :title="t('atx.sendWol')"
          :aria-busy="sending"
          :disabled="!normalizedMac || !canSend"
          @click="send(normalizedMac)"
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
      <Button v-if="selectedDevice?.savedAlias" variant="outline" size="sm"
        class="max-w-full text-xs" :disabled="!canEdit"
        @click="editAlias(selectedDevice.mac_address, $event)">
        <span class="truncate">{{ t('atx.removeSavedAlias', { alias: selectedDevice.savedAlias }) }}</span>
      </Button>
    </div>

    <form
      v-if="editor"
      ref="editorForm"
      class="space-y-2 rounded-md border p-2"
      :aria-busy="saving"
      @submit.prevent="changeAlias(confirmRemoval)"
    >
      <p class="font-mono text-xs">{{ editor.mac }}</p>
      <template v-if="confirmRemoval">
        <p class="break-words text-xs">{{ aliasDraft }}</p>
        <p class="text-xs">{{ t('atx.removeAliasConfirm') }}</p>
      </template>
      <template v-else>
        <Label :for="aliasId" class="text-xs">{{ t('atx.deviceAlias') }}</Label>
        <Input
          :id="aliasId"
          v-model="aliasDraft"
          class="h-8 text-xs"
          :disabled="saving"
          :aria-invalid="aliasError === 'atx.aliasInvalid'"
          :aria-describedby="aliasError ? `${aliasId}-error` : undefined"
          @input="aliasError = ''"
        />
      </template>
      <p v-if="aliasError" :id="`${aliasId}-error`" role="alert" class="text-xs text-destructive">
        {{ t(aliasError) }}
      </p>
      <div class="flex flex-wrap gap-1">
        <Button type="submit" size="sm" class="h-8 text-xs" :variant="confirmRemoval ? 'destructive' : 'default'" :disabled="!canEdit">
          {{ t(saving ? 'common.loading' : confirmRemoval ? 'atx.removeAlias' : 'common.save') }}
        </Button>
        <Button type="button" variant="ghost" size="sm" class="h-8 text-xs" :disabled="saving" @click="cancelEditor">
          {{ t('common.cancel') }}
        </Button>
      </div>
      <Button
        v-if="editor.exists && !confirmRemoval"
        type="button"
        variant="ghost"
        size="sm"
        class="h-8 text-xs text-destructive"
        :disabled="saving"
        @click="askToRemoveAlias"
      >
        {{ t('atx.removeAlias') }}
      </Button>
    </form>

    <div v-if="targetState === 'failed'" class="flex items-center gap-2 text-xs text-destructive">
      <p role="alert">{{ t('atx.targetsLoadFailed') }}</p>
      <Button variant="outline" size="sm" @click="loadTargets">{{ t('common.retry') }}</Button>
    </div>

    <div class="space-y-1">
      <Separator />
      <h3 class="text-xs font-medium">{{ t('atx.namedDevices') }}</h3>
      <p v-if="deviceState === 'loading' || targetState === 'loading'" role="status" class="text-xs text-muted-foreground">
        {{ t('common.loading') }}
      </p>
      <p v-else-if="deviceState === 'unsupported'" class="text-xs text-muted-foreground">
        {{ t('atx.devicesUnsupported') }}
      </p>
      <div v-else-if="deviceState === 'failed'" class="flex items-center gap-2 text-xs text-destructive">
        <p role="alert">{{ t('atx.devicesLoadFailed') }}</p>
        <Button variant="outline" size="sm" class="h-7 text-xs" :disabled="saving" @click="loadDevices">
          {{ t('common.retry') }}
        </Button>
      </div>
      <p v-else-if="!named.size" class="text-xs text-muted-foreground">{{ t('atx.noSavedDevices') }}</p>
      <ul v-if="named.size" class="max-h-40 space-y-1 overflow-y-auto">
        <li v-for="[mac, device] in named" :key="mac" class="flex items-center gap-1">
          <Button variant="ghost" size="sm" class="h-auto min-w-0 flex-1 shrink flex-col items-start gap-0 px-2 py-1 text-xs"
            :title="device.alias" @click="wolMacAddress = mac">
            <span class="max-w-full truncate">{{ device.alias }}</span>
            <span class="font-mono text-muted-foreground">{{ mac }}</span>
          </Button>
          <Button variant="ghost" size="icon-sm" :disabled="!canSend"
            :aria-label="`${t('atx.sendWol')} (${device.alias}, ${mac})`"
            :title="t('atx.sendWol')" @click="send(mac)">
            <Send class="size-3.5" />
          </Button>
          <span v-if="device.targetId" class="grid size-8 place-items-center text-muted-foreground"
            :title="t('atx.managedTarget')" role="img" :aria-label="t('atx.managedTarget')">
            <Monitor class="size-3.5" />
          </span>
          <Button v-else variant="ghost" size="icon-sm" :disabled="!canEdit"
            :aria-label="`${t('atx.editAlias')} (${mac})`" :title="t('atx.editAlias')"
            @click="editAlias(mac, $event)">
            <Pencil class="size-3.5" />
          </Button>
        </li>
      </ul>
    </div>

    <p v-if="historyState === 'loading'" role="status" class="text-xs text-muted-foreground">{{ t('common.loading') }}</p>
    <div v-else-if="historyState === 'failed'" class="flex items-center gap-2 text-xs text-destructive">
      <p role="alert">{{ t('atx.historyLoadFailed') }}</p>
      <Button variant="outline" size="sm" class="h-7 text-xs" @click="loadHistory">
        {{ t('common.retry') }}
      </Button>
    </div>
    <div v-if="recent.length" class="space-y-1">
      <Separator />
      <h3 class="text-xs font-medium">{{ t('atx.recentMac') }}</h3>
      <ul class="space-y-1">
        <li v-for="device in recent" :key="device.mac_address" class="flex items-center gap-1">
          <Button
            variant="ghost"
            size="sm"
            class="h-8 flex-1 justify-start px-2 font-mono text-xs"
            @click="wolMacAddress = device.mac_address"
          >
            {{ device.mac_address }}
          </Button>
          <Button
            v-if="deviceState !== 'unsupported'"
            variant="ghost"
            size="icon-sm"
            :aria-label="`${t('atx.saveDevice')} (${device.mac_address})`"
            :title="t('atx.saveDevice')"
            :disabled="!canEdit"
            @click="editAlias(device.mac_address, $event)"
          >
            <Plus class="size-3.5" />
          </Button>
        </li>
      </ul>
    </div>
  </div>
</template>
