
import { type CanonicalKey } from '@/types/generated'
import { keys } from '@/lib/keyboardMappings'

export interface CharKeyMapping {
  key: CanonicalKey
  shift: boolean // Whether Shift modifier is needed
}

const charToKeyMap: Record<string, CharKeyMapping> = {
  a: { key: keys.KeyA, shift: false },
  b: { key: keys.KeyB, shift: false },
  c: { key: keys.KeyC, shift: false },
  d: { key: keys.KeyD, shift: false },
  e: { key: keys.KeyE, shift: false },
  f: { key: keys.KeyF, shift: false },
  g: { key: keys.KeyG, shift: false },
  h: { key: keys.KeyH, shift: false },
  i: { key: keys.KeyI, shift: false },
  j: { key: keys.KeyJ, shift: false },
  k: { key: keys.KeyK, shift: false },
  l: { key: keys.KeyL, shift: false },
  m: { key: keys.KeyM, shift: false },
  n: { key: keys.KeyN, shift: false },
  o: { key: keys.KeyO, shift: false },
  p: { key: keys.KeyP, shift: false },
  q: { key: keys.KeyQ, shift: false },
  r: { key: keys.KeyR, shift: false },
  s: { key: keys.KeyS, shift: false },
  t: { key: keys.KeyT, shift: false },
  u: { key: keys.KeyU, shift: false },
  v: { key: keys.KeyV, shift: false },
  w: { key: keys.KeyW, shift: false },
  x: { key: keys.KeyX, shift: false },
  y: { key: keys.KeyY, shift: false },
  z: { key: keys.KeyZ, shift: false },

  A: { key: keys.KeyA, shift: true },
  B: { key: keys.KeyB, shift: true },
  C: { key: keys.KeyC, shift: true },
  D: { key: keys.KeyD, shift: true },
  E: { key: keys.KeyE, shift: true },
  F: { key: keys.KeyF, shift: true },
  G: { key: keys.KeyG, shift: true },
  H: { key: keys.KeyH, shift: true },
  I: { key: keys.KeyI, shift: true },
  J: { key: keys.KeyJ, shift: true },
  K: { key: keys.KeyK, shift: true },
  L: { key: keys.KeyL, shift: true },
  M: { key: keys.KeyM, shift: true },
  N: { key: keys.KeyN, shift: true },
  O: { key: keys.KeyO, shift: true },
  P: { key: keys.KeyP, shift: true },
  Q: { key: keys.KeyQ, shift: true },
  R: { key: keys.KeyR, shift: true },
  S: { key: keys.KeyS, shift: true },
  T: { key: keys.KeyT, shift: true },
  U: { key: keys.KeyU, shift: true },
  V: { key: keys.KeyV, shift: true },
  W: { key: keys.KeyW, shift: true },
  X: { key: keys.KeyX, shift: true },
  Y: { key: keys.KeyY, shift: true },
  Z: { key: keys.KeyZ, shift: true },

  '0': { key: keys.Digit0, shift: false },
  '1': { key: keys.Digit1, shift: false },
  '2': { key: keys.Digit2, shift: false },
  '3': { key: keys.Digit3, shift: false },
  '4': { key: keys.Digit4, shift: false },
  '5': { key: keys.Digit5, shift: false },
  '6': { key: keys.Digit6, shift: false },
  '7': { key: keys.Digit7, shift: false },
  '8': { key: keys.Digit8, shift: false },
  '9': { key: keys.Digit9, shift: false },

  ')': { key: keys.Digit0, shift: true },
  '!': { key: keys.Digit1, shift: true },
  '@': { key: keys.Digit2, shift: true },
  '#': { key: keys.Digit3, shift: true },
  '$': { key: keys.Digit4, shift: true },
  '%': { key: keys.Digit5, shift: true },
  '^': { key: keys.Digit6, shift: true },
  '&': { key: keys.Digit7, shift: true },
  '*': { key: keys.Digit8, shift: true },
  '(': { key: keys.Digit9, shift: true },

  '-': { key: keys.Minus, shift: false },
  '=': { key: keys.Equal, shift: false },
  '[': { key: keys.BracketLeft, shift: false },
  ']': { key: keys.BracketRight, shift: false },
  '\\': { key: keys.Backslash, shift: false },
  ';': { key: keys.Semicolon, shift: false },
  "'": { key: keys.Quote, shift: false },
  '`': { key: keys.Backquote, shift: false },
  ',': { key: keys.Comma, shift: false },
  '.': { key: keys.Period, shift: false },
  '/': { key: keys.Slash, shift: false },

  _: { key: keys.Minus, shift: true },
  '+': { key: keys.Equal, shift: true },
  '{': { key: keys.BracketLeft, shift: true },
  '}': { key: keys.BracketRight, shift: true },
  '|': { key: keys.Backslash, shift: true },
  ':': { key: keys.Semicolon, shift: true },
  '"': { key: keys.Quote, shift: true },
  '~': { key: keys.Backquote, shift: true },
  '<': { key: keys.Comma, shift: true },
  '>': { key: keys.Period, shift: true },
  '?': { key: keys.Slash, shift: true },

  ' ': { key: keys.Space, shift: false },
  '\t': { key: keys.Tab, shift: false },
  '\n': { key: keys.Enter, shift: false },
  '\r': { key: keys.Enter, shift: false },
}

/**
 * Get canonical key and modifier state for a character
 * @param char - Single character to convert
 * @returns CharKeyMapping or null if character is not mappable
 */
export function charToKey(char: string): CharKeyMapping | null {
  if (char.length !== 1) return null
  return charToKeyMap[char] ?? null
}

export type PasteRemoteOs = 'none' | 'windows' | 'macos' | 'linux'

export interface HidKeyStroke {
  type: 'down' | 'up'
  key: CanonicalKey
  modifier: number
}

const MOD_CTRL = 0x01
const MOD_SHIFT = 0x02
const MOD_ALT = 0x04
const MOD_CTRL_ALT = MOD_CTRL | MOD_ALT

const hexKeys: Record<string, CanonicalKey> = {
  '0': keys.Digit0,
  '1': keys.Digit1,
  '2': keys.Digit2,
  '3': keys.Digit3,
  '4': keys.Digit4,
  '5': keys.Digit5,
  '6': keys.Digit6,
  '7': keys.Digit7,
  '8': keys.Digit8,
  '9': keys.Digit9,
  a: keys.KeyA,
  b: keys.KeyB,
  c: keys.KeyC,
  d: keys.KeyD,
  e: keys.KeyE,
  f: keys.KeyF,
}

const numpadKeys: Record<string, CanonicalKey> = {
  '0': keys.Numpad0,
  '1': keys.Numpad1,
  '2': keys.Numpad2,
  '3': keys.Numpad3,
  '4': keys.Numpad4,
  '5': keys.Numpad5,
  '6': keys.Numpad6,
  '7': keys.Numpad7,
  '8': keys.Numpad8,
  '9': keys.Numpad9,
}

function tap(key: CanonicalKey, modifier: number): HidKeyStroke[] {
  return [
    { type: 'down', key, modifier },
    { type: 'up', key, modifier },
  ]
}

function unicodeHex(codePoint: number, remoteOs: Exclude<PasteRemoteOs, 'none'>): string | null {
  // Control characters cannot be entered through Unicode input methods.
  if (codePoint < 0x20 || codePoint === 0x7f || codePoint > 0x10ffff) return null
  if (remoteOs === 'linux') return codePoint.toString(16)
  // Windows Alt+hex and macOS Unicode Hex Input handle BMP code units (4 digits).
  if (codePoint > 0xffff) return null
  return codePoint.toString(16).padStart(4, '0')
}

function buildUnicodeSequence(
  char: string,
  remoteOs: Exclude<PasteRemoteOs, 'none'>,
): HidKeyStroke[] | null {
  const codePoint = char.codePointAt(0)
  if (codePoint === undefined) return null
  const hex = unicodeHex(codePoint, remoteOs)
  if (!hex) return null

  if (remoteOs === 'windows') {
    const strokes: HidKeyStroke[] = [
      { type: 'down', key: keys.AltLeft, modifier: MOD_ALT },
      ...tap(keys.NumpadAdd, MOD_ALT),
    ]
    for (const digit of hex) {
      // Windows Alt+hex inputs digits 0-9 on the numpad, but letters A-F on
      // the main keyboard (the numpad has no letter keys). Adding Ctrl while
      // pressing A-F keeps Windows applications from treating Alt+letter as
      // a menu accelerator (which would trigger shortcuts / Time-Date).
      const isDigit = /^\d$/.test(digit)
      const key = isDigit ? numpadKeys[digit] : hexKeys[digit]
      if (!key) return null
      strokes.push(...tap(key, isDigit ? MOD_ALT : MOD_CTRL_ALT))
    }
    strokes.push({ type: 'up', key: keys.AltLeft, modifier: 0 })
    return strokes
  }

  if (remoteOs === 'macos') {
    const strokes: HidKeyStroke[] = [
      { type: 'down', key: keys.AltLeft, modifier: MOD_ALT },
    ]
    for (const digit of hex) {
      const key = hexKeys[digit]
      if (!key) return null
      strokes.push(...tap(key, MOD_ALT))
    }
    strokes.push({ type: 'up', key: keys.AltLeft, modifier: 0 })
    return strokes
  }

  const strokes: HidKeyStroke[] = [
    { type: 'down', key: keys.ControlLeft, modifier: MOD_CTRL },
    { type: 'down', key: keys.ShiftLeft, modifier: MOD_CTRL | MOD_SHIFT },
    ...tap(keys.KeyU, MOD_CTRL | MOD_SHIFT),
    { type: 'up', key: keys.ShiftLeft, modifier: MOD_CTRL },
    { type: 'up', key: keys.ControlLeft, modifier: 0 },
  ]
  for (const digit of hex) {
    const key = hexKeys[digit]
    if (!key) return null
    strokes.push(...tap(key, 0))
  }
  strokes.push(...tap(keys.Space, 0))
  return strokes
}

/**
 * Build the physical HID key sequence for a character.
 * Falls back to the target OS Unicode input method for characters outside
 * the US keyboard layout when a remote OS is selected.
 */
export function buildKeySequence(
  char: string,
  remoteOs: PasteRemoteOs = 'none',
): HidKeyStroke[] | null {
  const mapping = charToKey(char)
  if (mapping) {
    const modifier = mapping.shift ? MOD_SHIFT : 0
    return tap(mapping.key, modifier)
  }
  if (remoteOs === 'none') return null
  return buildUnicodeSequence(char, remoteOs)
}

/**
 * Check if a character can be typed via HID
 * @param char - Single character to check
 */
export function isTypableChar(char: string, remoteOs: PasteRemoteOs = 'none'): boolean {
  return buildKeySequence(char, remoteOs) !== null
}

/**
 * Get statistics about text typeability
 * @param text - Text to analyze
 * @returns Object with total, typable, and untypable character counts
 */
export function analyzeText(text: string, remoteOs: PasteRemoteOs = 'none'): {
  total: number
  typable: number
  untypable: number
  untypableChars: string[]
} {
  const untypableChars: string[] = []
  let typable = 0
  let untypable = 0

  for (const char of text) {
    if (isTypableChar(char, remoteOs)) {
      typable++
    } else {
      untypable++
      if (!untypableChars.includes(char)) {
        untypableChars.push(char)
      }
    }
  }

  return {
    total: text.length,
    typable,
    untypable,
    untypableChars,
  }
}
