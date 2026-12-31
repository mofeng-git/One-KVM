import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { toast } from 'vue-sonner'
import { atxConfigApi, type WolDeviceEntry, type WolHistoryEntry } from '@/api/config'
import { ApiError } from '@/api/request'
import { useTargetsStore } from '@/stores/targets'

// Requests can outlive the popover. A reopened panel must wait for a pending
// write and refresh its own lists when that write or a wake request finishes.
const sending = ref(false)
const saving = ref(false)
const historyRevision = ref(0)

interface NamedDevice extends WolDeviceEntry {
  targetId?: string
  savedAlias?: string
}

export function normalizeMac(input: string) {
  const mac = input.trim().toUpperCase()
  if (/^[0-9A-F]{12}$/.test(mac)) return mac.match(/.{2}/g)!.join(':')
  if (/^(?:[0-9A-F]{2}[:-]){5}[0-9A-F]{2}$/.test(mac)) return mac.replace(/-/g, ':')
  return null
}

export function useWol() {
  const { t } = useI18n()
  const targets = useTargetsStore()
  const devices = ref<WolDeviceEntry[]>([])
  const history = ref<WolHistoryEntry[]>([])
  const deviceState = ref<'loading' | 'ready' | 'unsupported' | 'failed'>('loading')
  const historyState = ref<'loading' | 'ready' | 'failed'>('loading')
  const targetState = ref<'loading' | 'ready' | 'failed'>(targets.loaded ? 'ready' : 'loading')
  let historyRequest = 0
  let devicesRequest = 0

  const named = computed(() => {
    const rows = new Map<string, NamedDevice>()
    for (const { target } of targets.items) {
      const mac = normalizeMac(target.wol.mac ?? '')
      if (!mac || (rows.has(mac) && target.id !== targets.activeId)) continue
      rows.set(mac, { mac_address: mac, alias: target.name, targetId: target.id })
    }
    for (const device of devices.value) {
      const target = rows.get(device.mac_address)
      // A saved alias can predate target setup. Keep it removable so it
      // doesn't permanently occupy one of the 50 saved-device slots.
      if (target) target.savedAlias = device.alias
      else rows.set(device.mac_address, device)
    }
    return rows
  })
  const recent = computed(() =>
    history.value.filter(row => !named.value.has(row.mac_address)).slice(0, 5))
  const canSend = computed(() => !sending.value && targetState.value === 'ready')
  const canEdit = computed(() =>
    !saving.value && deviceState.value === 'ready' && targetState.value === 'ready')

  async function loadTargets() {
    targetState.value = 'loading'
    try {
      await targets.load()
      targetState.value = 'ready'
    } catch (error) {
      // Servers predating multi-target support only have the ordinary WOL route.
      targetState.value = error instanceof ApiError && error.status === 404 ? 'ready' : 'failed'
    }
  }

  async function loadHistory() {
    const request = ++historyRequest
    historyState.value = 'loading'
    try {
      const response = await atxConfigApi.getWolHistory(50)
      if (request !== historyRequest) return
      history.value = response.history
      historyState.value = 'ready'
    } catch {
      if (request === historyRequest) historyState.value = 'failed'
    }
  }

  async function loadDevices() {
    if (saving.value) return
    const request = ++devicesRequest
    deviceState.value = 'loading'
    try {
      const response = await atxConfigApi.getWolDevices()
      if (request !== devicesRequest) return
      devices.value = response.devices
      deviceState.value = 'ready'
    } catch (error) {
      if (request !== devicesRequest) return
      deviceState.value = error instanceof ApiError && error.status === 404 ? 'unsupported' : 'failed'
    }
  }

  async function send(mac: string | null) {
    if (!mac || !canSend.value) return
    const id = named.value.get(mac)?.targetId
    sending.value = true
    try {
      if (id) await targets.wake(id)
      else await atxConfigApi.sendWol(mac)
      toast.success(t('targets.wakeSent', { mac }))
      historyRevision.value++
    } catch {
      // The target API reports its own errors. Never retry on the global interface.
      if (!id) toast.error(t('atx.wolFailed'))
    } finally {
      sending.value = false
    }
  }

  async function changeDevice(mac: string, alias: string | null) {
    if (!canEdit.value) return false
    const device = named.value.get(mac)
    if (device?.targetId && (alias !== null || !device.savedAlias)) return false
    saving.value = true
    try {
      if (alias === null) await atxConfigApi.removeWolDevice(mac)
      else await atxConfigApi.saveWolDevice(mac, alias)
      toast.success(t(alias === null ? 'atx.aliasRemoved' : 'atx.aliasSaved'))
      return true
    } finally {
      saving.value = false
    }
  }

  if (!targets.loaded) void loadTargets()
  watch(historyRevision, loadHistory, { immediate: true })
  watch(saving, pending => {
    if (pending) devicesRequest++
    else void loadDevices()
  }, { immediate: true })

  return {
    named, recent, deviceState, historyState, targetState,
    canSend, canEdit, sending, saving, send, changeDevice,
    loadTargets, loadHistory, loadDevices,
  }
}
