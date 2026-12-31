export function neutralGamepadReport(): Uint8Array {
  return new Uint8Array([0, 0, 0, 128, 128, 128, 128, 0, 0, 8])
}

function axisByte(value: number | undefined): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) return 128
  const deadzoned = Math.abs(value) < 0.05 ? 0 : value
  return Math.max(0, Math.min(255, Math.round((deadzoned + 1) * 127.5)))
}

function buttonPressed(pad: Gamepad, index: number): boolean {
  const button = pad.buttons[index]
  return !!button && (button.pressed || button.value > 0.5)
}

export function buildGamepadReport(pad: Gamepad): Uint8Array {
  const report = new Uint8Array(10)
  let buttons = 0
  for (let i = 0; i < 24; i++) {
    if (buttonPressed(pad, i)) buttons |= 1 << i
  }
  report[0] = buttons & 0xff
  report[1] = (buttons >>> 8) & 0xff
  report[2] = (buttons >>> 16) & 0xff
  report[3] = axisByte(pad.axes[0])
  report[4] = axisByte(pad.axes[1])
  report[5] = axisByte(pad.axes[2])
  report[6] = axisByte(pad.axes[3])
  const leftTrigger = pad.buttons[6]?.value ?? 0
  const rightTrigger = pad.buttons[7]?.value ?? 0
  report[7] = Math.max(0, Math.min(255, Math.round(leftTrigger * 255)))
  report[8] = Math.max(0, Math.min(255, Math.round(rightTrigger * 255)))

  const up = buttonPressed(pad, 12)
  const down = buttonPressed(pad, 13)
  const left = buttonPressed(pad, 14)
  const right = buttonPressed(pad, 15)
  let hat = 8
  if (up) hat = left ? 7 : right ? 1 : 0
  else if (down) hat = left ? 5 : right ? 3 : 4
  else if (left) hat = 6
  else if (right) hat = 2
  report[9] = hat
  return report
}
