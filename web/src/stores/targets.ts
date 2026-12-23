import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { targetsApi } from '@/api'
import type { TargetRequest, TargetView } from '@/types/generated'
import { useWebSocket } from '@/composables/useWebSocket'

/** Older configurations may store "auto" instead of a capture device path. */
export function targetVideoDevice(item: TargetView) {
  const device = item.target.video.device?.trim()
  return device && device.toLowerCase() !== 'auto' ? device : null
}

export interface TargetChangedEvent {
  active_id?: string | null
  name?: string | null
  error?: string
}

/** Target computers of a multi-target controller. Empty in single-target mode. */
export const useTargetsStore = defineStore('targets', () => {
  const enabled = ref(false)
  const items = ref<TargetView[]>([])
  const activeId = ref<string | null>(null)
  const loaded = ref(false)
  const switchingTo = ref<string | null>(null)
  const lastError = ref<string | null>(null)

  /** More than one target: show the target picker. */
  const multi = computed(() => items.value.length > 1)
  const active = computed(() =>
    items.value.find(item => item.target.id === activeId.value) ?? null)

  let inFlight: Promise<void> | null = null

  function load(): Promise<void> {
    if (inFlight) return inFlight
    inFlight = targetsApi.list().then((response) => {
      enabled.value = response.enabled
      items.value = response.targets
      activeId.value = response.active_id ?? null
      loaded.value = true
    }).finally(() => {
      inFlight = null
    })
    return inFlight
  }

  async function activate(id: string, force = false) {
    if (id === activeId.value) return
    switchingTo.value = id
    try {
      const response = await targetsApi.activate(id, force)
      activeId.value = response.active.id
      return response
    } finally {
      switchingTo.value = null
      await load()
    }
  }

  async function create(target: TargetRequest) {
    const created = await targetsApi.create(target)
    await load()
    return created
  }

  async function update(id: string, target: TargetRequest) {
    const response = await targetsApi.update(id, target)
    await load()
    return response
  }

  async function remove(id: string) {
    await targetsApi.remove(id)
    await load()
  }

  async function setEnabled(value: boolean) {
    const response = await targetsApi.setMode(value)
    enabled.value = response.enabled
    items.value = response.targets
    activeId.value = response.active_id ?? null
  }

  function get(id: string) {
    return items.value.find(item => item.target.id === id) ?? null
  }

  function wake(id: string) {
    return targetsApi.wake(id)
  }

  // Keep every open page in sync when another client switches targets.
  const { on, off, connect } = useWebSocket()
  let listening = 0

  function handleSwitching(data: { to_id: string }) {
    switchingTo.value = data.to_id
  }

  function handleChanged(data: TargetChangedEvent) {
    switchingTo.value = null
    lastError.value = data.error ?? null
    void load()
  }

  /** Subscribe to target events; returns an unsubscribe function. */
  function listen(): () => void {
    if (listening++ === 0) {
      on('target.switching', handleSwitching)
      on('target.changed', handleChanged)
      connect()
    }
    return () => {
      if (--listening === 0) {
        off('target.switching', handleSwitching)
        off('target.changed', handleChanged)
      }
    }
  }

  return {
    enabled,
    items,
    activeId,
    active,
    loaded,
    multi,
    switchingTo,
    lastError,
    load,
    activate,
    create,
    update,
    remove,
    wake,
    setEnabled,
    get,
    listen,
  }
})
