<script setup lang="ts">
import { onUnmounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { toast } from 'vue-sonner'
import { ArrowRightLeft, Pencil, Plus, Power, Trash2 } from 'lucide-vue-next'
import { configApi, type DeviceList } from '@/api'
import type { TargetView } from '@/types/generated'
import { useTargetsStore } from '@/stores/targets'
import { usesCh9329 } from '@/lib/hidGuide'
import CardTitle from '@/components/SettingsCardTitle.vue'
import { Card, CardContent, CardHeader } from '@/components/ui/card'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'

/** Multi-computer mode switch and the list of computers. */
const props = defineProps<{ active: boolean }>()
const emit = defineEmits<{ (event: 'open', id: string): void }>()
const { t } = useI18n()
const targets = useTargetsStore()

const devices = ref<DeviceList | null>(null)
const addOpen = ref(false)
const addName = ref('')
const adding = ref(false)
const deleteTarget = ref<TargetView | null>(null)

async function refresh() {
  try {
    const [, deviceList] = await Promise.all([targets.load(), configApi.listDevices()])
    devices.value = deviceList
  } catch {
    // request() already reported the error.
  }
}

let stopListening: (() => void) | null = null
watch(() => props.active, (active) => {
  if (active) {
    void refresh()
    stopListening ??= targets.listen()
  }
}, { immediate: true })
onUnmounted(() => stopListening?.())

function videoLabel(item: TargetView): { text: string; missing: boolean } {
  if (!item.target.video.device) return { text: t('targets.auto'), missing: false }
  if (!item.video_node) return { text: t('targets.missing'), missing: true }
  const device = devices.value?.video.find(entry => entry.path === item.video_node)
  return { text: device ? `${device.name} (${item.video_node})` : item.video_node, missing: false }
}

function hidLabel(item: TargetView): { text: string; missing: boolean } {
  const hid = item.target.hid
  const backend = t(`hidGuide.driver_${hid.backend}`)
  if (usesCh9329(hid.backend)) {
    if (!hid.ch9329_port) return { text: backend, missing: false }
    if (!item.serial_node) return { text: `${backend} · ${t('targets.missing')}`, missing: true }
    return { text: `${backend} · ${item.serial_node}`, missing: false }
  }
  if (hid.backend === 'bluetooth' && hid.bluetooth.peer) {
    return { text: `${backend} · ${hid.bluetooth.peer}`, missing: false }
  }
  return { text: backend, missing: false }
}

function powerLabel(item: TargetView): string {
  const parts = []
  if (item.target.atx.enabled) parts.push(t(`targets.atxDriver_${item.target.atx.driver}`))
  if (item.target.wol.mac) parts.push(t('targets.wolShort'))
  return parts.join(' · ') || t('targets.none')
}

function openAdd() {
  addName.value = ''
  addOpen.value = true
}

async function add() {
  const name = addName.value.trim()
  if (!name) {
    toast.error(t('targets.nameRequired'))
    return
  }
  adding.value = true
  try {
    const created = await targets.create({ name })
    addOpen.value = false
    emit('open', created.id)
  } catch {
    // request() already reported the error.
  } finally {
    adding.value = false
  }
}

async function activate(item: TargetView) {
  try {
    const response = await targets.activate(item.target.id)
    for (const warning of response?.warnings ?? []) toast.warning(warning)
  } catch {
    // request() already reported the error.
  }
}

async function wake(item: TargetView) {
  try {
    const response = await targets.wake(item.target.id)
    toast.success(t('targets.wakeSent', { mac: response.mac_address }))
  } catch {
    // request() already reported the error.
  }
}

async function confirmDelete() {
  const item = deleteTarget.value
  deleteTarget.value = null
  if (!item) return
  try {
    await targets.remove(item.target.id)
  } catch {
    // request() already reported the error.
  }
}
</script>

<template>
<Card v-if="targets.enabled">
  <CardHeader class="settings-card-heading">
    <CardTitle :help="t('targets.desc')">{{ t('targets.title') }}</CardTitle>
    <div class="settings-card-actions">
      <Button size="sm" @click="openAdd">
        <Plus class="size-4 mr-2" />
        {{ t('targets.add') }}
      </Button>
    </div>
  </CardHeader>
  <CardContent>
    <div class="rounded-md border overflow-x-auto">
      <Table class="min-w-[720px]">
        <TableHeader>
          <TableRow class="bg-muted/40 hover:bg-muted/40">
            <TableHead>{{ t('targets.name') }}</TableHead>
            <TableHead>{{ t('targets.tabVideo') }}</TableHead>
            <TableHead>{{ t('targets.tabHid') }}</TableHead>
            <TableHead>{{ t('targets.tabPower') }}</TableHead>
            <TableHead class="text-right">{{ t('targets.actions') }}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          <TableRow v-for="item in targets.items" :key="item.target.id"
            class="cursor-pointer" @click="emit('open', item.target.id)">
            <TableCell>
              <div class="flex items-center gap-2">
                <span class="font-medium truncate max-w-[160px]" :title="item.target.name">
                  {{ item.target.name }}
                </span>
                <Badge v-if="item.target.id === targets.activeId" variant="secondary">
                  {{ t('targets.active') }}
                </Badge>
              </div>
            </TableCell>
            <TableCell class="text-xs">
              <span :class="videoLabel(item).missing && 'text-destructive'"
                :title="item.target.video.device ?? ''">{{ videoLabel(item).text }}</span>
            </TableCell>
            <TableCell class="text-xs">
              <span :class="hidLabel(item).missing && 'text-destructive'">{{ hidLabel(item).text }}</span>
            </TableCell>
            <TableCell class="text-xs">{{ powerLabel(item) }}</TableCell>
            <TableCell class="text-right" @click.stop>
              <div class="flex justify-end gap-1">
                <Button v-if="item.target.id !== targets.activeId" variant="outline" size="sm"
                  :disabled="targets.switchingTo !== null" @click="activate(item)">
                  <ArrowRightLeft class="size-4 mr-1" />
                  {{ t('targets.activate') }}
                </Button>
                <Button v-if="item.target.wol.mac" variant="ghost" size="icon-sm"
                  :title="t('targets.wake')" @click="wake(item)">
                  <Power class="size-4" />
                </Button>
                <Button variant="ghost" size="icon-sm" :title="t('targets.edit')"
                  @click="emit('open', item.target.id)">
                  <Pencil class="size-4" />
                </Button>
                <Button variant="ghost" size="icon-sm" :title="t('targets.delete')"
                  :disabled="item.target.id === targets.activeId"
                  @click="deleteTarget = item">
                  <Trash2 class="size-4" />
                </Button>
              </div>
            </TableCell>
          </TableRow>
        </TableBody>
      </Table>
    </div>
  </CardContent>
</Card>

<Dialog v-model:open="addOpen">
  <DialogContent class="w-[95vw] max-w-md">
    <DialogHeader>
      <DialogTitle>{{ t('targets.add') }}</DialogTitle>
    </DialogHeader>
    <div class="space-y-2 py-2">
      <Label for="target-add-name">{{ t('targets.name') }}</Label>
      <Input id="target-add-name" v-model="addName" :placeholder="t('targets.namePlaceholder')"
        @keyup.enter="add" />
      <p class="text-xs text-muted-foreground">{{ t('targets.addHint') }}</p>
    </div>
    <DialogFooter>
      <Button variant="outline" @click="addOpen = false">{{ t('common.cancel') }}</Button>
      <Button :disabled="adding" @click="add">{{ t('targets.add') }}</Button>
    </DialogFooter>
  </DialogContent>
</Dialog>

<AlertDialog :open="deleteTarget != null">
  <AlertDialogContent>
    <AlertDialogHeader>
      <AlertDialogTitle>{{ t('targets.deleteConfirmTitle') }}</AlertDialogTitle>
      <AlertDialogDescription>
        {{ t('targets.deleteConfirmDesc', { name: deleteTarget?.target.name ?? '' }) }}
      </AlertDialogDescription>
    </AlertDialogHeader>
    <AlertDialogFooter>
      <AlertDialogCancel @click="deleteTarget = null">{{ t('common.cancel') }}</AlertDialogCancel>
      <AlertDialogAction
        class="bg-destructive text-destructive-foreground hover:bg-destructive/90"
        @click="confirmDelete()">
        {{ t('targets.delete') }}
      </AlertDialogAction>
    </AlertDialogFooter>
  </AlertDialogContent>
</AlertDialog>
</template>
