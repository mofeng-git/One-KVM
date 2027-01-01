export function validEdid(bytes: number[]) {
  return bytes.length === 256 && bytes[18] === 1 && bytes[126] === 1 &&
    [0, 255, 255, 255, 255, 255, 255, 0].every((n, i) => n === bytes[i]) &&
    [0, 128].every(i => bytes.slice(i, i + 128).reduce((sum, n) => sum + n, 0) % 256 === 0)
}

export function edidSummary(bytes: number[]) {
  let name = ''
  for (const offset of [54, 72, 90, 108]) {
    if (!bytes[offset] && !bytes[offset + 1] && bytes[offset + 3] === 252) {
      name = String.fromCharCode(...bytes.slice(offset + 5, offset + 18)).replace(/[^ -~]/g, '').trim()
    }
  }
  const x = bytes[56]! + ((bytes[58]! & 240) << 4)
  const y = bytes[59]! + ((bytes[61]! & 240) << 4)
  const totalX = x + bytes[57]! + ((bytes[58]! & 15) << 8)
  const totalY = y + bytes[60]! + ((bytes[61]! & 15) << 8)
  const refresh = Math.round((bytes[54]! + bytes[55]! * 256) * 10000 / (totalX * totalY))
  return { name: name || 'HDMI', timing: refresh && x && y && !(bytes[71]! & 128) ? `${x} × ${y} · ${refresh} Hz` : 'EDID 1.' + bytes[19] }
}
