// CTA-861 video identification codes. Group aspect-ratio variants that have
// identical resolution and nominal refresh rate. An "i" indicates field rate.
type Mode = [resolution: string, hz: number]
const videoCodes = new Map<number, Mode>()
function codes(first: number, resolution: string, ...rates: number[]) {
  rates.forEach((rate, i) => videoCodes.set(first + i, [resolution, rate]))
}
codes(1, '640×480', 59.94)
codes(2, '720×480', 59.94, 59.94)
codes(4, '1280×720', 60)
codes(5, '1920×1080i', 60)
for (const [base, h, rate] of [[6, 480, 59.94], [21, 576, 50]] as const) {
  for (const [i, w] of [1440, 2880].entries()) {
    codes(base + 4*i, `${w}×${h}i`, rate, rate)
    codes(base + 4*i + 2, `${w}×${h/2}`, rate, rate)
  }
  codes(base + 8, `1440×${h}`, rate, rate)
}
codes(16, '1920×1080', 60)
codes(17, '720×576', 50, 50)
codes(19, '1280×720', 50)
codes(20, '1920×1080i', 50)
codes(31, '1920×1080', 50, 24, 25, 30)
codes(35, '2880×480', 59.94, 59.94)
codes(37, '2880×576', 50, 50)
codes(39, '1920×1080i', 50, 100)
codes(41, '1280×720', 100)
codes(46, '1920×1080i', 120)
codes(47, '1280×720', 120)
for (const [vic, h, hz] of [[42,576,100], [48,480,119.88], [52,576,200], [56,480,239.76]] as const) {
  codes(vic, `720×${h}`, hz, hz)
  codes(vic + 2, `1440×${h}i`, hz, hz)
}
codes(60, '1280×720', 24, 25, 30)
codes(63, '1920×1080', 120, 100)
for (const [i, resolution] of ['1280×720', '1920×1080', '1680×720', '2560×1080'].entries()) {
  codes(65 + 7*i, resolution, 24, 25, 30, 50, 60, 100, 120)
}
for (const vic of [93, 98, 103]) codes(vic, vic === 98 ? '4096×2160' : '3840×2160', 24, 25, 30, 50, 60)
codes(108, '1280×720', 48, 48)
codes(110, '1680×720', 48)
codes(111, '1920×1080', 48, 48)
codes(113, '2560×1080', 48)
codes(114, '3840×2160', 48)
codes(115, '4096×2160', 48)
codes(116, '3840×2160', 48, 100, 120, 100, 120)
codes(121, '5120×2160', 24, 25, 30, 48, 50, 60, 100)
codes(193, '5120×2160', 120)
for (const vic of [194, 202, 210]) codes(vic, vic === 210 ? '10240×4320' : '7680×4320', 24, 25, 30, 48, 50, 60, 100, 120)
codes(218, '4096×2160', 100, 120)

// EDID established timings, MSB first in bytes 35–37 and descriptor 0xF7.
const established: Mode[] = [
  ['720×400',70], ['720×400',88], ['640×480',60], ['640×480',67], ['640×480',72], ['640×480',75],
  ['800×600',56], ['800×600',60], ['800×600',72], ['800×600',75], ['832×624',75], ['1024×768i',87],
  ['1024×768',60], ['1024×768',70], ['1024×768',75], ['1280×1024',75], ['1152×870',75],
]
const establishedIII: Mode[] = [
  ['640×350',85], ['640×400',85], ['720×400',85], ['640×480',85], ['848×480',60], ['800×600',85],
  ['1024×768',85], ['1152×864',75], ['1280×768',60], ['1280×768',60], ['1280×768',75], ['1280×768',85],
  ['1280×960',60], ['1280×960',85], ['1280×1024',60], ['1280×1024',85], ['1360×768',60],
  ['1440×900',60], ['1440×900',60], ['1440×900',75], ['1440×900',85], ['1400×1050',60],
  ['1400×1050',60], ['1400×1050',75], ['1400×1050',85], ['1680×1050',60], ['1680×1050',60],
  ['1680×1050',75], ['1680×1050',85], ['1600×1200',60], ['1600×1200',65], ['1600×1200',70],
  ['1600×1200',75], ['1600×1200',85], ['1792×1344',60], ['1792×1344',75], ['1856×1392',60],
  ['1856×1392',75], ['1920×1200',60], ['1920×1200',60], ['1920×1200',75], ['1920×1200',85],
  ['1920×1440',60], ['1920×1440',75],
]

function detailed(b: Uint8Array, i: number): Mode | undefined {
  const clock = (b[i]! + 256*b[i+1]!) * 10000
  const w = b[i+2]! + ((b[i+4]! & 240) << 4)
  const h = b[i+5]! + ((b[i+7]! & 240) << 4)
  if (!clock || !w || !h) return
  const interlaced = !!(b[i+17]! & 128)
  const pixels = w + b[i+3]! + ((b[i+4]! & 15) << 8)
  const lines = h + b[i+6]! + ((b[i+7]! & 15) << 8) + (interlaced ? 0.5 : 0)
  return [`${w}×${interlaced ? 2*h + 'i' : h}`, Number((clock / pixels / lines).toFixed(2))]
}

const codecs = ['', 'LPCM', 'AC-3', 'MPEG-1', 'MP3', 'MPEG-2', 'AAC LC', 'DTS', 'ATRAC',
  'DSD', 'E-AC-3', 'DTS-HD', 'MAT', 'DST', 'WMA Pro']
function audioDescriptor(header: number, rates: number, flags: number) {
  const format = (header >> 3) & 15
  const codec = format === 15 ? `EXT ${flags >> 3}` : codecs[format] || '—'
  const khz = [32, 44.1, 48, 88.2, 96, 176.4, 192].filter((_, i) => rates & (1 << i))
  const bits = format === 1 ? [16, 20, 24].filter((_, i) => flags & (1 << i)) : []
  return {codec, channels: (header & 7) + 1, khz, bits}
}

export function parseEdid(input: string) {
  const hex = input.replace(/\s/g, '').toLowerCase()
  if (!/^00ffffffffffff00[0-9a-f]{496}$/.test(hex)) return null
  const b = Uint8Array.from(hex.match(/../g)!, pair => Number.parseInt(pair, 16))
  if (b[126] !== 1 || [0, 128].some(i => b.slice(i, i + 128).reduce((x, y) => x + y) % 256)) return null
  const vendor = (b[8]! << 8) | b[9]!
  const manufacturer = [10, 5, 0].map(s => String.fromCharCode(64 + ((vendor >> s) & 31))).join('')
  const modes = new Map<string, Set<number>>()
  const unknownVics = new Set<number>()
  const audioFormats: ReturnType<typeof audioDescriptor>[] = []
  const hdrFormats = new Set<string>()
  const colors = new Set<string>()
  let monitor = ''
  function add(mode?: Mode, only420 = false) {
    if (!mode) return
    const resolution = mode[0] + (only420 ? ' · 4:2:0' : '')
    if (!modes.has(resolution)) modes.set(resolution, new Set())
    modes.get(resolution)!.add(mode[1])
  }
  function standard(start: number, count: number) {
    for (let i = start; i < start + 2*count; i += 2) {
      if (b[i]! <= 1) continue
      const w = (b[i]! + 31) * 8
      const ratio = [b[19]! < 3 ? 1 : 10/16, 3/4, 4/5, 9/16][b[i+1]! >> 6]!
      add([`${w}×${Math.round(w * ratio)}`, (b[i+1]! & 63) + 60])
    }
  }
  function bitmap(start: number, list: Mode[]) {
    list.forEach((mode, i) => {
      if (b[start + (i >> 3)]! & (128 >> (i % 8))) add(mode)
    })
  }
  let first: Mode | undefined
  for (let i = 54; i <= 108; i += 18) {
    if (b[i] || b[i+1]) {
      const mode = detailed(b, i)
      first ??= mode
      add(mode)
    } else if (b[i+3] === 0xfc) monitor = String.fromCharCode(...b.slice(i+5, i+18)).split('\n')[0]!.replace(/[^ -~]/g, '').trim()
    else if (b[i+3] === 0xfa) standard(i+5, 6)
    else if (b[i+3] === 0xf7) bitmap(i+6, establishedIII)
  }
  const timing = first ? `${first[0].replace('×', ' × ')} · ${first[1]} Hz` : ''
  standard(38, 8)
  bitmap(35, established)
  if (b[128] === 2) {
    const end = 128 + b[130]!
    if (end > 255 || (end > 128 && end < 132)) return null
    colors.add('RGB')
    if (b[131]! & 32) colors.add('YCbCr 4:4:4')
    if (b[131]! & 16) colors.add('YCbCr 4:2:2')
    for (let i = 132; i < end;) {
      const tag = b[i]! >> 5, size = b[i]! & 31
      if (i + size >= end) return null
      const block = b.slice(i+1, i+1+size)
      const ext = tag === 7 ? block[0] : undefined
      if (tag === 1) {
        for (let j = 0; j+2 < size; j += 3) {
          audioFormats.push(audioDescriptor(block[j]!, block[j+1]!, block[j+2]!))
        }
      }
      if (tag === 2 || ext === 14) {
        for (const svd of block.slice(tag === 2 ? 0 : 1)) {
          const vic = svd >= 129 && svd <= 192 ? svd & 127 : svd
          const mode = videoCodes.get(vic)
          if (mode) add(mode, ext === 14)
          else unknownVics.add(vic)
        }
      }
      if (ext === 14 || ext === 15) colors.add('YCbCr 4:2:0')
      if (ext === 6 && size >= 3) {
        if (block[1]! & 2) hdrFormats.add('HDR')
        if (block[1]! & 4) hdrFormats.add('PQ (ST 2084)')
        if (block[1]! & 8) hdrFormats.add('HLG')
        if (block[2]! & 1) hdrFormats.add('Static Metadata Type 1')
      }
      if (ext === 7 && size >= 4) {
        for (let j = 1; j+2 < size && block[j]! >= 2 && j+block[j]! < size; j += block[j]! + 1) {
          hdrFormats.add(`Dynamic Metadata Type ${block[j+1]! + 256*block[j+2]!}`)
        }
      }
      if (ext === 1 && size >= 5) {
        const oui = block[1]! | (block[2]! << 8) | (block[3]! << 16)
        if (oui === 0x00d046) hdrFormats.add('Dolby Vision')
        if (oui === 0x90848b) hdrFormats.add('HDR10+')
      }
      // HDMI 1.4 vendor block can advertise UHD timings outside the video block.
      if (tag === 3 && block[0] === 3 && block[1] === 12 && block[2] === 0 && (block[7]! & 32)) {
        const offset = 9 + (block[7]! & 128 ? 2 : 0) + (block[7]! & 64 ? 2 : 0)
        const count = block[offset]! >> 5
        for (const code of block.slice(offset+1, offset+1+count)) add(videoCodes.get([0,95,94,93,98][code]!))
      }
      i += 1 + size
    }
    if ((b[131]! & 64) && !audioFormats.some(a => a.codec === 'LPCM')) {
      audioFormats.unshift(audioDescriptor(9, 7, 1))
    }
    if (end >= 132) {
      for (let i = end; i + 18 <= 255; i += 18) add(detailed(b, i))
    }
  }
  const resolutions = Array.from(modes, ([resolution, rates]) => ({
    resolution, rates: [...rates].sort((a, b) => a - b),
  })).sort((a, b) => parseInt(b.resolution) - parseInt(a.resolution))
  return {
    hex, bytes: b, manufacturer, monitor, timing, resolutions, unknownVics: [...unknownVics],
    version: `${b[18]}.${b[19]}`, cta: b[128] === 2 ? b[129] : undefined,
    audioFormats, hdrFormats: [...hdrFormats], colors: [...colors],
  }
}
