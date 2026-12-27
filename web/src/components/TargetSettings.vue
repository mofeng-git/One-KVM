<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { toast } from 'vue-sonner'
import { ArrowRightLeft, Pencil, Plus, RadioTower, Trash2, TriangleAlert } from 'lucide-vue-next'
import { configApi, type DeviceList } from '@/api'
import type { TargetView } from '@/types/generated'
import { targetVideoDevice, useTargetsStore } from '@/stores/targets'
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

const emit = defineEmits<{ (event: 'open', id: string): void }>()
const { t } = useI18n()
const targets = useTargetsStore()

const devices = ref<DeviceList | null>(null)
const addOpen = ref(false)
const addName = ref('')
const adding = ref(false)
const deleteTarget = ref<TargetView | null>(null)

onMounted(async () => {
  try {
    devices.value = await configApi.listDevices()
  } catch {
    // request() already reported the error.
  }
})

function videoLabel(item: TargetView): { text: string; missing: boolean } {
  if (!targetVideoDevice(item)) return { text: t('targets.videoUnset'), missing: true }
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

const rows = computed(() => targets.items.map(item => ({
  item,
  video: videoLabel(item),
  hid: hidLabel(item),
})))

function openAdd() {
  addName.value = ''
  addOpen.value = true
}

async function add() {
  if (adding.value) return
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
<Card>
  <CardHeader class="settings-card-heading">
    <CardTitle>{{ t('targets.title') }}</CardTitle>
    <div class="settings-card-actions">
      <Button size="sm" @click="openAdd">
        <Plus class="size-4 mr-2" />
        {{ t('targets.add') }}
      </Button>
    </div>
  </CardHeader>
  <CardContent>
    <div class="@container rounded-md border">
      <Table>
        <TableHeader class="@max-3xl:hidden">
          <TableRow class="bg-muted/40 hover:bg-muted/40">
            <TableHead>{{ t('targets.name') }}</TableHead>
            <TableHead>{{ t('targets.tabVideo') }}</TableHead>
            <TableHead>{{ t('targets.tabHid') }}</TableHead>
            <TableHead>{{ t('targets.tabPower') }}</TableHead>
            <TableHead class="text-right">{{ t('targets.actions') }}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          <TableRow v-for="{ item, video, hid } in rows" :key="item.target.id"
            class="cursor-pointer @max-3xl:grid @max-3xl:gap-1.5 @max-3xl:p-3" @click="emit('open', item.target.id)">
            <TableCell class="@max-3xl:min-w-0 @max-3xl:p-0">
              <div class="flex items-center gap-2">
                <button type="button" class="truncate font-medium hover:underline @3xl:max-w-40"
                  :title="item.target.name" @click.stop="emit('open', item.target.id)">
                  {{ item.target.name }}
                </button>
                <Badge v-if="item.target.id === targets.activeId" variant="secondary">
                  <span class="size-1.5 rounded-full bg-success" />{{ t('targets.active') }}
                </Badge>
              </div>
            </TableCell>
            <TableCell class="text-xs whitespace-normal wrap-anywhere @max-3xl:flex @max-3xl:gap-2 @max-3xl:p-0">
              <span class="text-muted-foreground @3xl:hidden">{{ t('targets.tabVideo') }}</span>
              <span class="inline-flex items-center gap-1" :class="video.missing && 'text-warning'"
                :title="targetVideoDevice(item) ?? ''">
                <TriangleAlert v-if="video.missing" class="size-3.5 shrink-0" />
                {{ video.text }}
              </span>
            </TableCell>
            <TableCell class="text-xs whitespace-normal wrap-anywhere @max-3xl:flex @max-3xl:gap-2 @max-3xl:p-0">
              <span class="text-muted-foreground @3xl:hidden">{{ t('targets.tabHid') }}</span>
              <span class="inline-flex items-center gap-1" :class="hid.missing && 'text-warning'">
                <TriangleAlert v-if="hid.missing" class="size-3.5 shrink-0" />
                {{ hid.text }}
              </span>
            </TableCell>
            <TableCell class="text-xs whitespace-normal wrap-anywhere @max-3xl:flex @max-3xl:gap-2 @max-3xl:p-0">
              <span class="text-muted-foreground @3xl:hidden">{{ t('targets.tabPower') }}</span>
              {{ powerLabel(item) }}
            </TableCell>
            <TableCell class="text-right @max-3xl:p-0" @click.stop>
              <div class="flex justify-end gap-1 @max-3xl:mt-1 @max-3xl:flex-wrap">
                <Button v-if="item.target.id !== targets.activeId" variant="outline" size="sm"
                  :disabled="!targetVideoDevice(item) || targets.switchingTo !== null" @click="activate(item)">
                  <ArrowRightLeft class="size-4 mr-1" />
                  {{ t('targets.activate') }}
                </Button>
                <Button v-if="item.target.wol.mac" variant="ghost" size="icon-sm"
                  :aria-label="t('targets.wake')" :title="t('targets.wake')" @click="wake(item)">
                  <RadioTower class="size-4" />
                </Button>
                <Button variant="ghost" size="icon-sm" :title="t('targets.edit')"
                  @click="emit('open', item.target.id)">
                  <Pencil class="size-4" />
                </Button>
                <Button variant="ghost" size="icon-sm" :title="t('targets.delete')"
                  class="hover:bg-destructive/10 hover:text-destructive focus-visible:text-destructive"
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
