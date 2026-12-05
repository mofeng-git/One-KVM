import { onUnmounted, ref, type Ref } from 'vue'
import { buildWsUrl } from '@/types/websocket'

const FRAME_HEADER_LEN = 17
const MAX_DECODE_QUEUE = 3
const CONNECT_TIMEOUT_MS = 5000

export function isWebCodecsAvailable(): boolean {
  return typeof window !== 'undefined' && window.isSecureContext &&
    typeof VideoDecoder !== 'undefined' && typeof EncodedVideoChunk !== 'undefined'
}

function codecFromSps(data: Uint8Array): string | undefined {
  // The last three bytes of either Annex-B start code are 00 00 01.
  for (let i = 0; i + 6 < data.length; i++) {
    if (data[i] !== 0 || data[i + 1] !== 0 || data[i + 2] !== 1) continue
    if ((data[i + 3]! & 0x1f) !== 7) continue
    const profile = data.subarray(i + 4, i + 7)
    return `avc1.${Array.from(profile, byte => byte.toString(16).padStart(2, '0')).join('')}`
  }
  return undefined
}

export function useH264Direct(canvasRef: Ref<HTMLCanvasElement | null>) {
  const state = ref<'idle' | 'connecting' | 'playing' | 'failed'>('idle')
  const size = ref<{ width: number; height: number } | null>(null)
  const fps = ref(0)
  let socket: WebSocket | null = null
  let decoder: VideoDecoder | null = null
  let codec: string | undefined
  let connectTimer: number | undefined
  let statsTimer: number | undefined
  let settleConnection: ((connected: boolean) => void) | undefined
  let frames = 0
  let lastSequence: bigint | undefined

  function clearDecoder() {
    if (decoder && decoder.state !== 'closed') decoder.close()
    decoder = null
    codec = undefined
    lastSequence = undefined
  }

  function finishConnect(connected: boolean) {
    window.clearTimeout(connectTimer)
    settleConnection?.(connected)
    settleConnection = undefined
  }

  function disconnect() {
    finishConnect(false)
    const previous = socket
    socket = null
    previous?.close()
    clearDecoder()
    window.clearInterval(statsTimer)
    frames = 0
    fps.value = 0
    size.value = null
    state.value = 'idle'
  }

  function fail(current: WebSocket) {
    if (current !== socket) return
    disconnect()
    state.value = 'failed'
  }

  function requestKeyframe(current: WebSocket) {
    if (current.readyState === WebSocket.OPEN) current.send('{"type":"keyframe"}')
  }

  function handleFrame(current: WebSocket, buffer: ArrayBuffer) {
    if (buffer.byteLength <= FRAME_HEADER_LEN) return
    const header = new DataView(buffer)
    const keyframe = Boolean(header.getUint8(0) & 1)
    const sequence = header.getBigUint64(9)
    const data = new Uint8Array(buffer, FRAME_HEADER_LEN)

    if (decoder && (decoder.decodeQueueSize >= MAX_DECODE_QUEUE ||
      (lastSequence !== undefined && sequence !== lastSequence + 1n && !keyframe))) {
      clearDecoder()
      if (!keyframe) requestKeyframe(current)
    }
    if (!keyframe && !decoder) return

    const nextCodec = keyframe ? codecFromSps(data) : undefined
    if (nextCodec && nextCodec !== codec) {
      clearDecoder()
      const next = new VideoDecoder({
        output(frame) {
          try {
            if (socket !== current || decoder !== next) return
            const canvas = canvasRef.value
            if (!canvas) return
            const { displayWidth: width, displayHeight: height } = frame
            if (canvas.width !== width) canvas.width = width
            if (canvas.height !== height) canvas.height = height
            canvas.getContext('2d')?.drawImage(frame, 0, 0)
            if (size.value?.width !== width || size.value.height !== height) size.value = { width, height }
            frames++
            state.value = 'playing'
          } finally {
            frame.close()
          }
        },
        error() {
          if (decoder === next) fail(current)
        },
      })
      decoder = next
      // WebCodecs accepts Annex-B when the configuration has no avcC description.
      next.configure({ codec: nextCodec, optimizeForLatency: true })
      codec = nextCodec
    }
    if (!decoder) return

    decoder.decode(new EncodedVideoChunk({
      type: keyframe ? 'key' : 'delta',
      timestamp: Number(header.getBigInt64(1)) * 1000,
      data,
    }))
    lastSequence = sequence
  }

  function connect(): Promise<boolean> {
    if (!isWebCodecsAvailable()) return Promise.resolve(false)
    if (socket?.readyState === WebSocket.OPEN) return Promise.resolve(true)
    disconnect()
    state.value = 'connecting'
    let current: WebSocket
    try {
      current = new WebSocket(buildWsUrl('/api/ws/video'))
    } catch {
      state.value = 'failed'
      return Promise.resolve(false)
    }
    socket = current
    current.binaryType = 'arraybuffer'
    current.onopen = () => {
      if (socket !== current) return
      finishConnect(true)
      let started = performance.now()
      statsTimer = window.setInterval(() => {
        const now = performance.now()
        fps.value = Math.round(frames * 1000 / (now - started))
        frames = 0
        started = now
      }, 1000)
    }
    current.onmessage = ({ data }) => {
      if (socket !== current || !(data instanceof ArrayBuffer)) return
      try {
        handleFrame(current, data)
      } catch {
        fail(current)
      }
    }
    current.onerror = current.onclose = () => fail(current)
    return new Promise(resolve => {
      settleConnection = resolve
      connectTimer = window.setTimeout(() => fail(current), CONNECT_TIMEOUT_MS)
    })
  }

  onUnmounted(disconnect)
  return { state, size, fps, connect, disconnect }
}
