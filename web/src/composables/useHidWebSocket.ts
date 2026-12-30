import { ref } from 'vue'
import {
  type HidKeyboardEvent,
  type HidKeyboardBatchStroke,
  type HidMouseEvent,
  type HidConsumerEvent,
  encodeKeyboardEvent,
  encodeKeyboardBatch,
  encodeMouseEvent,
  encodeConsumerEvent,
  encodeGamepadReport,
  RESP_OK,
  RESP_ERR_HID_UNAVAILABLE,
  RESP_ERR_INVALID_MESSAGE,
  RESP_RETRY_AFTER_RESET,
} from '@/types/hid'
import { buildWsUrl, WS_RECONNECT_DELAY } from '@/types/websocket'

export type { HidKeyboardEvent, HidMouseEvent, HidConsumerEvent }

let wsInstance: WebSocket | null = null
const connected = ref(false)
const reconnectAttempts = ref(0)
const networkError = ref(false)
const networkErrorMessage = ref<string | null>(null)
let reconnectTimeout: number | null = null
const hidUnavailable = ref(false)

let connectionPromise: Promise<boolean> | null = null
let connectionResolved = false
let settleConnection: ((connected: boolean) => void) | null = null

function connect(): Promise<boolean> {
  if (wsInstance && wsInstance.readyState === WebSocket.OPEN && connectionResolved) {
    return Promise.resolve(true)
  }

  if (connectionPromise && !connectionResolved) {
    return connectionPromise
  }

  if (reconnectTimeout !== null) {
    clearTimeout(reconnectTimeout)
    reconnectTimeout = null
  }
  connectionResolved = false
  connectionPromise = new Promise((resolve) => {
    settleConnection = resolve
    networkError.value = false
    networkErrorMessage.value = null
    hidUnavailable.value = false

    const url = buildWsUrl('/api/ws/hid')

    try {
      const socket = new WebSocket(url)
      wsInstance = socket
      socket.binaryType = 'arraybuffer'

      socket.onopen = () => {
        if (wsInstance !== socket) return
        connected.value = true
        networkError.value = false
        reconnectAttempts.value = 0
      }

      socket.onmessage = (e) => {
        if (wsInstance !== socket) return
        if (e.data instanceof ArrayBuffer) {
          const view = new DataView(e.data)
          if (view.byteLength >= 1) {
            const code = view.getUint8(0)
            if (code === RESP_OK) {
              hidUnavailable.value = false
              networkError.value = false
              connectionResolved = true
              resolve(true)
            } else if (code === RESP_ERR_HID_UNAVAILABLE) {
              // HID is not available, mark it and don't trigger reconnection
              hidUnavailable.value = true
              networkError.value = false
              connectionResolved = true
              resolve(true)
            } else if (code === RESP_RETRY_AFTER_RESET) {
              // The server closes this session. Allow the normal reconnect
              // path to open a fresh one when the controller has recovered.
              hidUnavailable.value = false
            } else if (code === RESP_ERR_INVALID_MESSAGE) {
              console.warn('[HID] Server rejected message as invalid')
            }
          }
        }
      }

      socket.onclose = () => {
        if (wsInstance !== socket) return
        wsInstance = null
        resolve(false)
        settleConnection = null
        connected.value = false
        connectionResolved = false
        connectionPromise = null

        // Don't auto-reconnect if HID is unavailable
        if (hidUnavailable.value) {
          resolve(false)
          return
        }

        // Auto-reconnect with infinite retry for network errors
        networkError.value = true
        networkErrorMessage.value = 'HID WebSocket disconnected'
        reconnectAttempts.value++
        reconnectTimeout = window.setTimeout(() => connect(), WS_RECONNECT_DELAY)
      }

      socket.onerror = () => {
        if (wsInstance !== socket) return
        networkError.value = true
        networkErrorMessage.value = 'Network connection failed'
        resolve(false)
      }
    } catch (err) {
      console.error('[HID] Failed to create connection:', err)
      connectionResolved = true
      connectionPromise = null
      resolve(false)
    }
  })

  return connectionPromise
}

function disconnect() {
  if (reconnectTimeout !== null) {
    clearTimeout(reconnectTimeout)
    reconnectTimeout = null
  }

  const socket = wsInstance
  wsInstance = null
  socket?.close()
  settleConnection?.(false)
  settleConnection = null
  connected.value = false
  networkError.value = false
  networkErrorMessage.value = null
  reconnectAttempts.value = 0
  hidUnavailable.value = false

  connectionPromise = null
  connectionResolved = false
}

function sendKeyboard(event: HidKeyboardEvent): Promise<void> {
  return new Promise((resolve, reject) => {
    if (!wsInstance || wsInstance.readyState !== WebSocket.OPEN) {
      reject(new Error('WebSocket not connected'))
      return
    }

    try {
      wsInstance.send(encodeKeyboardEvent(event))
      resolve()
    } catch (err) {
      reject(err)
    }
  })
}

function sendKeyboardBatch(strokes: HidKeyboardBatchStroke[]): Promise<void> {
  return new Promise((resolve, reject) => {
    if (!wsInstance || wsInstance.readyState !== WebSocket.OPEN) {
      reject(new Error('WebSocket not connected'))
      return
    }
    try {
      wsInstance.send(encodeKeyboardBatch(strokes))
      resolve()
    } catch (err) {
      reject(err)
    }
  })
}

function _sendMouseInternal(event: HidMouseEvent): Promise<void> {
  return new Promise((resolve, reject) => {
    if (!wsInstance || wsInstance.readyState !== WebSocket.OPEN) {
      reject(new Error('WebSocket not connected'))
      return
    }

    try {
      wsInstance.send(encodeMouseEvent(event))
      resolve()
    } catch (err) {
      reject(err)
    }
  })
}

function sendMouse(event: HidMouseEvent): Promise<void> {
  return _sendMouseInternal(event)
}

function sendConsumer(event: HidConsumerEvent): Promise<void> {
  return new Promise((resolve, reject) => {
    if (!wsInstance || wsInstance.readyState !== WebSocket.OPEN) {
      reject(new Error('WebSocket not connected'))
      return
    }

    try {
      wsInstance.send(encodeConsumerEvent(event))
      resolve()
    } catch (err) {
      reject(err)
    }
  })
}

function sendGamepad(report: Uint8Array): Promise<void> {
  return new Promise((resolve, reject) => {
    if (!wsInstance || wsInstance.readyState !== WebSocket.OPEN) {
      reject(new Error('WebSocket not connected'))
      return
    }
    try {
      wsInstance.send(encodeGamepadReport(report))
      resolve()
    } catch (err) {
      reject(err)
    }
  })
}

export function useHidWebSocket() {
  return {
    connected,
    reconnectAttempts,
    networkError,
    networkErrorMessage,
    hidUnavailable,
    connect,
    disconnect,
    sendKeyboard,
    sendKeyboardBatch,
    sendMouse,
    sendConsumer,
    sendGamepad,
  }
}

if (typeof window !== 'undefined') {
  window.addEventListener('beforeunload', () => {
    disconnect()
  })
}
